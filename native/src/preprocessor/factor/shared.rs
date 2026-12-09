use super::super::{components, dependencies, structure::Structure, Component, Directive, Search};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn separator(
    layout: &Structure,
    search: &Search,
    component: Component,
) -> Option<Vec<String>> {
    if !layout.complete || search.held.len() >= 16 {
        return None;
    }
    let (tests, candidates) = candidates(search, component);
    let separates = |names: &[&String]| {
        let mut held = search.held.clone();
        held.extend(names.iter().map(|name| ((*name).clone(), false)));
        let owners = components::components(
            search.headers,
            &layout.scopes,
            component.fixed,
            search.language,
            &search.live,
            &held,
        );
        tests.iter().any(|&i| owners[i] != owners[tests[0]])
    };
    for &name in &candidates {
        if separates(&[name]) {
            return Some(vec![name.clone()]);
        }
    }
    let mut cut: Vec<_> = candidates
        .into_iter()
        .filter(|name| {
            let mut scopes = BTreeSet::new();
            tests.iter().any(|&i| {
                let header = &search.headers[i];
                let (Directive::If(words) | Directive::Elif(words)) = &header.directive else {
                    return false;
                };
                if words.contains(name) {
                    let scope = layout
                        .scopes
                        .partition_point(|r| r.end <= header.range.start);
                    scopes.insert(scope);
                }
                scopes.len() > 1
            })
        })
        .collect();
    if cut.len() < 2 || !separates(&cut) {
        return None;
    }
    for i in (0..cut.len()).rev() {
        let removed = cut.remove(i);
        if !separates(&cut) {
            cut.insert(i, removed);
        }
    }
    (cut.len() <= 16 - search.held.len()).then(|| cut.into_iter().cloned().collect())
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
