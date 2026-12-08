use super::super::{components, factor::Split, structure::Structure, Component, Directive, Search};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Regions {
    pub owners: Vec<Option<usize>>,
    pub indices: BTreeSet<usize>,
    pub shared: Vec<usize>,
}

pub(super) fn regions(
    structure: &Structure,
    text: &str,
    search: &Search,
    component: Component,
    split: Option<Split>,
) -> Option<Regions> {
    if !structure.complete || structure.scopes.len() < 2 {
        return None;
    }
    let headers = search.headers;
    let mut owners = vec![None; headers.len()];
    let mut shared = Vec::new();
    for group in &structure.groups {
        let first = group.tests[0];
        if !search.live[first]
            || component.owners[first] != component.index
            || component.fixed[first].is_some()
        {
            continue;
        }
        let span = headers[first].range.start..headers[group.end].range.end;
        let changes_environment = headers[first..group.end].iter().any(changes_environment);
        if !changes_environment && text[span.clone()].trim().is_empty() {
            continue;
        }
        let scope = single_scope(structure, span).filter(|_| !changes_environment);
        for &i in &group.tests {
            owners[i] = scope;
        }
        if scope.is_none() {
            shared.extend_from_slice(&group.tests);
        }
    }
    shared.sort_unstable();
    let indices: BTreeSet<_> = owners.iter().flatten().copied().collect();
    if indices.len() < 2 {
        return None;
    }
    let regions = Regions {
        owners,
        indices,
        shared,
    };
    if let Some(split) = split {
        let tables = table_paths(
            regions.owners.iter().flatten().copied(),
            regions.shared.len(),
        );
        let solver_work = table_cost(
            regions.owners.iter().flatten().copied(),
            regions.shared.len(),
            true,
        );
        if tables > search.remaining / search.projection_cost()
            || solver_work > split_paths(structure, search, component, &regions, split)
        {
            return None;
        }
    }
    Some(regions)
}

fn changes_environment(header: &super::super::Header) -> bool {
    matches!(
        header.directive,
        Directive::Define(_) | Directive::Undef(_) | Directive::Line(_) | Directive::Error
    )
}

fn single_scope(structure: &Structure, span: std::ops::Range<usize>) -> Option<usize> {
    let scopes = &structure.scopes;
    let i = scopes.partition_point(|r| r.end <= span.start);
    let r = scopes.get(i)?;
    if r.start >= span.end || scopes.get(i + 1).is_some_and(|next| next.start < span.end) {
        return None;
    }
    ((span.start <= r.start && r.end <= span.end) || (r.start <= span.start && span.end <= r.end))
        .then_some(i)
}

fn split_paths(
    layout: &Structure,
    search: &Search,
    component: Component,
    regions: &Regions,
    split: Split,
) -> usize {
    let mut held = search.held.clone();
    let mut fixed = component.fixed.to_vec();
    let arms = match split {
        Split::Symbols(names) => {
            held.extend(names.iter().map(|name| (name.clone(), false)));
            combinations(names.len())
        }
        Split::Arms(tests) => {
            for &i in tests {
                fixed[i] = Some(false);
            }
            tests.len() + 1
        }
    };
    let partition = |scopes: &[std::ops::Range<usize>]| {
        components::components(
            search.headers,
            scopes,
            &fixed,
            search.language,
            &search.live,
            &held,
        )
    };
    let children = partition(&layout.scopes);
    let statements = partition(&[]);
    let mut groups = BTreeMap::new();
    for group in &layout.groups {
        let i = group.tests[0];
        if !search.live[i] || fixed[i].is_some() || component.owners[i] != component.index {
            continue;
        }
        groups
            .entry(children[i])
            .or_insert_with(Vec::new)
            .push(group);
    }
    let cost = groups
        .values()
        .map(|groups| {
            let tests = groups.iter().flat_map(|g| g.tests.iter().copied());
            if groups[0].statements.as_ref().is_some_and(|scope| {
                groups.iter().all(|g| {
                    g.statements
                        .as_ref()
                        .is_some_and(|s| s.function == scope.function)
                })
            }) {
                return table_paths(tests.map(|i| statements[i]), 0);
            }
            let shared = tests
                .clone()
                .filter(|&i| regions.shared.binary_search(&i).is_ok())
                .count();
            table_cost(tests.filter_map(|i| regions.owners[i]), shared, true)
        })
        .fold(1_usize, usize::saturating_add);
    cost.saturating_mul(arms)
}

fn table_paths(owners: impl Iterator<Item = usize>, shared: usize) -> usize {
    table_cost(owners, shared, false)
}

fn table_cost(owners: impl Iterator<Item = usize>, shared: usize, solve: bool) -> usize {
    let mut counts = BTreeMap::new();
    for scope in owners {
        *counts.entry(scope).or_insert(0_usize) += 1;
    }
    let paths = counts
        .values()
        .map(|&count| combinations(count).saturating_mul(if solve { count.max(1) } else { 1 }))
        .fold(0_usize, usize::saturating_add);
    if shared == 0 {
        paths
    } else {
        paths.saturating_add(2).saturating_mul(combinations(shared))
    }
}

fn combinations(count: usize) -> usize {
    1_usize
        .checked_shl(count.min(usize::BITS as usize) as u32)
        .unwrap_or(usize::MAX)
}
