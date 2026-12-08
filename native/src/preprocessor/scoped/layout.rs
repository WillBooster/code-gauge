use super::super::{components, structure::Structure, Directive, Search};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Regions {
    pub owners: Vec<Option<usize>>,
    pub indices: BTreeSet<usize>,
    pub shared: Vec<usize>,
}

pub(super) fn regions(structure: &Structure, text: &str, search: &Search) -> Option<Regions> {
    if !structure.complete || structure.scopes.len() < 2 {
        return None;
    }
    let headers = search.headers;
    let mut owners = vec![None; headers.len()];
    let mut indices = BTreeSet::new();
    let mut shared = Vec::new();
    for group in &structure.groups {
        let first = group.tests[0];
        if !search.live[first] {
            continue;
        }
        let span = headers[first].range.start..headers[group.end].range.end;
        let changes_environment = headers[first..group.end].iter().any(|h| {
            matches!(
                h.directive,
                Directive::Define(_) | Directive::Undef(_) | Directive::Line(_) | Directive::Error
            )
        });
        if !changes_environment && text[span.clone()].trim().is_empty() {
            continue;
        }
        let scope = single_scope(structure, span).filter(|_| !changes_environment);
        if let Some(scope) = scope {
            indices.insert(scope);
            for &i in &group.tests {
                owners[i] = Some(scope);
            }
        } else {
            shared.extend_from_slice(&group.tests);
        }
    }
    (indices.len() > 1 && shares_inputs(search, structure, &owners)).then_some(Regions {
        owners,
        indices,
        shared,
    })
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

fn shares_inputs(search: &Search, structure: &Structure, owners: &[Option<usize>]) -> bool {
    let headers = search.headers;
    let groups = components::components(
        headers,
        &structure.scopes,
        &vec![None; headers.len()],
        search.language,
        &search.live,
        &search.held,
    );
    let mut seen = BTreeMap::new();
    groups.iter().zip(owners).any(|(group, scope)| {
        scope.is_some_and(|index| seen.insert(group, index).is_some_and(|old| old != index))
    })
}
