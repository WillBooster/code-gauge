use super::super::{structure::Structure, Component, Directive, Search};
use std::collections::BTreeSet;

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
    has_split: bool,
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
    let indices: BTreeSet<_> = owners.iter().flatten().copied().collect();
    let available = search.remaining / search.projection_cost();
    (indices.len() > 1 && (!has_split || table_paths(&owners, shared.len()) <= available))
        .then_some(Regions {
            owners,
            indices,
            shared,
        })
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

fn table_paths(owners: &[Option<usize>], shared: usize) -> usize {
    let mut counts = std::collections::BTreeMap::new();
    for &scope in owners.iter().flatten() {
        *counts.entry(scope).or_insert(0_usize) += 1;
    }
    let paths = counts
        .values()
        .map(|&count| combinations(count))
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
