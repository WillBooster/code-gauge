use super::super::{components, structure::Structure, Directive, Search};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Regions {
    pub owners: Vec<Option<usize>>,
    pub indices: BTreeSet<usize>,
}

pub(super) fn regions(structure: &Structure, text: &str, search: &Search) -> Option<Regions> {
    if !structure.complete || structure.scopes.len() < 2 {
        return None;
    }
    let headers = search.headers;
    let first = structure.scopes.first()?.start;
    let mut owners = vec![None; headers.len()];
    let mut sizes = BTreeMap::new();
    let mut preamble = 0;
    for group in &structure.groups {
        let opener = group.tests[0];
        if !search.live[opener] {
            continue;
        }
        let start = headers[opener].range.start;
        let end = headers[group.end].range.end;
        if end <= first && text[start..end].trim().is_empty() {
            preamble += group.tests.len();
            continue;
        }
        group.statements.as_ref()?;
        let scope = containing_scope(structure, start, end)?;
        *sizes.entry(scope).or_insert(0) += group.tests.len();
        for &i in &group.tests {
            owners[i] = Some(scope);
        }
    }
    if sizes.len() < 2 || sizes.values().any(|&n| n + preamble > 8) {
        return None;
    }
    if headers.iter().any(|h| {
        h.range.start >= first
            && matches!(
                h.directive,
                Directive::Define(_) | Directive::Undef(_) | Directive::Line(_) | Directive::Error
            )
    }) {
        return None;
    }
    shares_inputs(search, structure, &owners).then(|| Regions {
        owners,
        indices: sizes.into_keys().collect(),
    })
}

fn containing_scope(structure: &Structure, start: usize, end: usize) -> Option<usize> {
    let scope = structure.scopes.partition_point(|range| range.end <= start);
    let range = structure.scopes.get(scope)?;
    (range.start < start && end < range.end).then_some(scope)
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
