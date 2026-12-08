use super::{enumerate, layout::Regions, Component, Environment, Model, Search};
use std::collections::BTreeMap;

type SharedChoices = BTreeMap<Vec<Option<bool>>, Model>;

pub(super) fn shared(
    search: &mut Search,
    component: Component,
    regions: &Regions,
) -> Result<Option<SharedChoices>, String> {
    let mut env = Environment::new(search.language, &search.held)?;
    let pinned: Vec<_> = regions.owners.iter().map(|o| o.map(|_| false)).collect();
    let mut choices = BTreeMap::new();
    let offsets: Vec<_> = regions
        .shared
        .iter()
        .map(|&i| (i, search.headers[i].range.start))
        .collect();
    let complete = enumerate(search, &mut env, component, &pinned, |view, _, model| {
        let mut fixed = component.fixed.to_vec();
        for &(i, offset) in &offsets {
            fixed[i] = Some(
                view.conditions
                    .binary_search_by_key(&offset, |c| c.0)
                    .is_ok_and(|j| view.conditions[j].1),
            );
        }
        choices.entry(fixed).or_insert(model);
    })?;
    Ok(complete.then_some(choices))
}
