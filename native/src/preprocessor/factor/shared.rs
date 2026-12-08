use super::super::{components, dependencies, structure::Structure, Component, Directive, Search};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn separator(
    layout: &Structure,
    search: &Search,
    component: Component,
) -> Option<String> {
    if !layout.complete || search.held.len() >= 16 {
        return None;
    }
    let (tests, candidates) = candidates(search, component);
    for name in candidates {
        let mut held = search.held.clone();
        held.insert(name.clone(), false);
        let owners = components::components(
            search.headers,
            &layout.scopes,
            component.fixed,
            search.language,
            &search.live,
            &held,
        );
        if tests.iter().any(|&i| owners[i] != owners[tests[0]]) {
            return Some(name.clone());
        }
    }
    None
}

fn candidates<'a>(search: &Search<'a>, component: Component) -> (Vec<usize>, Vec<&'a String>) {
    let local: BTreeSet<_> = search
        .headers
        .iter()
        .filter_map(|h| match &h.directive {
            Directive::Define(d) => Some(d.name.as_str()),
            Directive::Undef(n) => Some(n.as_str()),
            _ => None,
        })
        .collect();
    let mut counts = BTreeMap::new();
    let mut tests = Vec::new();
    for (i, h) in search.headers.iter().enumerate() {
        if component.owners[i] != component.index || !search.live[i] || component.fixed[i].is_some()
        {
            continue;
        }
        let (Directive::If(words) | Directive::Elif(words)) = &h.directive else {
            continue;
        };
        tests.push(i);
        for (j, name) in words.iter().enumerate() {
            if (dependencies::defined_operand(words, j)
                || (search.language == "csharp" && name.starts_with("cs_")))
                && !local.contains(name.as_str())
                && !search.held.contains_key(name)
            {
                *counts.entry(name).or_insert(0_usize) += 1;
            }
        }
    }
    let mut candidates: Vec<_> = counts.into_iter().filter(|(_, count)| *count > 1).collect();
    candidates.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    (
        tests,
        candidates.into_iter().map(|(name, _)| name).collect(),
    )
}
