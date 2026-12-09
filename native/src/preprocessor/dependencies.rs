use super::{structure::Structure, Directive, Header};
use std::collections::{BTreeMap, BTreeSet};

enum Need<'a> {
    Group(usize),
    Macro(&'a str, bool),
}

pub(super) fn required(
    headers: &[Header],
    structure: &Structure,
    needed: impl Fn(usize) -> bool,
) -> Vec<bool> {
    if !structure.complete {
        return vec![true; headers.len()];
    }
    let local = writers(headers);
    let invalid = fallible_macros(headers);
    let mut live = vec![false; headers.len()];
    let (owners, mut pending) = roots(headers, structure, &invalid, needed);
    if !follow(&mut pending, headers, structure, &local, &owners, &mut live) {
        return vec![true; headers.len()];
    }
    for (i, header) in headers.iter().enumerate() {
        if matches!(
            header.directive,
            Directive::Else | Directive::End | Directive::Error
        ) {
            live[i] = owners[i].is_none_or(|id| live[structure.groups[id].tests[0]]);
        }
    }
    live
}

fn writers(headers: &[Header]) -> BTreeMap<&str, Vec<usize>> {
    let mut local = BTreeMap::<&str, Vec<usize>>::new();
    for (i, header) in headers.iter().enumerate() {
        let name = match &header.directive {
            Directive::Define(def) => def.name.as_str(),
            Directive::Undef(name) => name.as_str(),
            Directive::Line(_) => "__LINE__",
            _ => continue,
        };
        local.entry(name).or_default().push(i);
    }
    local
}

fn roots<'a>(
    headers: &'a [Header],
    structure: &Structure,
    invalid: &BTreeSet<&str>,
    needed: impl Fn(usize) -> bool,
) -> (Vec<Option<usize>>, Vec<Need<'a>>) {
    let mut owners = vec![None; headers.len()];
    let mut group = None;
    let mut next = 0;
    let mut pending = Vec::new();
    for (i, header) in headers.iter().enumerate() {
        if matches!(header.directive, Directive::If(_)) {
            group = Some(next);
            next += 1;
        }
        owners[i] = group;
        if matches!(header.directive, Directive::Line(_)) {
            pending.push(Need::Macro("__LINE__", true));
        }
        let feasibility = match &header.directive {
            Directive::Error => true,
            Directive::If(expr) | Directive::Elif(expr) => may_affect_validity(expr, invalid),
            _ => false,
        };
        if feasibility || needed(i) {
            pending.extend(group.map(Need::Group));
        }
        if matches!(header.directive, Directive::End) {
            group = structure.groups[group.unwrap()].parent;
        }
    }
    (owners, pending)
}

fn follow<'a>(
    pending: &mut Vec<Need<'a>>,
    headers: &'a [Header],
    structure: &Structure,
    local: &BTreeMap<&str, Vec<usize>>,
    owners: &[Option<usize>],
    live: &mut [bool],
) -> bool {
    let mut seen = BTreeSet::new();
    while let Some(need) = pending.pop() {
        match need {
            Need::Group(id) => {
                follow_group(id, structure, headers, live, pending);
            }
            Need::Macro(name, expand) if seen.insert((name, expand)) => {
                if let Some(indices) = local.get(name) {
                    if !follow_writes(indices, expand, headers, owners, live, pending) {
                        return false;
                    }
                }
            }
            Need::Macro(..) => {}
        }
    }
    true
}

fn follow_group<'a>(
    id: usize,
    structure: &Structure,
    headers: &'a [Header],
    live: &mut [bool],
    pending: &mut Vec<Need<'a>>,
) {
    let group = &structure.groups[id];
    if live[group.tests[0]] {
        return;
    }
    pending.extend(group.parent.map(Need::Group));
    for &test in &group.tests {
        live[test] = true;
        if let Directive::If(expr) | Directive::Elif(expr) = &headers[test].directive {
            pending.extend(reads(expr));
        }
    }
}

fn follow_writes<'a>(
    indices: &[usize],
    expand: bool,
    headers: &'a [Header],
    owners: &[Option<usize>],
    live: &mut [bool],
    pending: &mut Vec<Need<'a>>,
) -> bool {
    for &i in indices {
        live[i] = true;
        pending.extend(owners[i].map(Need::Group));
        if !expand {
            continue;
        }
        if let Directive::Line(tokens) = &headers[i].directive {
            pending.extend(reads(tokens));
        }
        if let Directive::Define(def) = &headers[i].directive {
            if def
                .replacement
                .iter()
                .any(|t| matches!(t.as_str(), "##" | "%:%:"))
            {
                return false;
            }
            pending.extend(reads(&def.replacement));
        }
    }
    true
}

fn reads(tokens: &[String]) -> impl Iterator<Item = Need<'_>> {
    tokens
        .iter()
        .enumerate()
        .filter(|(_, t)| t.as_str() != "defined" && crate::cpp::identifier(t))
        .map(|(i, t)| Need::Macro(t, !defined_operand(tokens, i)))
}

pub(super) fn defined_operand(tokens: &[String], i: usize) -> bool {
    let before = &tokens[..i];
    before.last().is_some_and(|t| t == "defined")
        || (before.last().is_some_and(|t| t == "(")
            && before.iter().rev().nth(1).is_some_and(|t| t == "defined"))
}

fn fallible_macros(headers: &[Header]) -> BTreeSet<&str> {
    let mut callers = BTreeMap::<&str, Vec<&str>>::new();
    let mut pending = Vec::new();
    for header in headers {
        let Directive::Define(def) = &header.directive else {
            continue;
        };
        if fallible(&def.replacement) {
            pending.push(def.name.as_str());
        }
        for token in reads(&def.replacement) {
            if let Need::Macro(name, true) = token {
                callers.entry(name).or_default().push(&def.name);
            }
        }
    }
    let mut invalid = BTreeSet::new();
    while let Some(name) = pending.pop() {
        if invalid.insert(name) {
            pending.extend(callers.get(name).into_iter().flatten().copied());
        }
    }
    invalid
}

fn may_affect_validity(tokens: &[String], invalid: &BTreeSet<&str>) -> bool {
    fallible(tokens)
        || reads(tokens)
            .any(|need| matches!(need, Need::Macro(name,true) if invalid.contains(name)))
}

fn fallible(tokens: &[String]) -> bool {
    tokens
        .iter()
        .any(|t| matches!(t.as_str(), "/" | "%" | "<<" | ">>" | "##" | "%:%:"))
        || tokens
            .windows(2)
            .any(|pair| pair[1] == "(" && pair[0] != "defined" && crate::cpp::identifier(&pair[0]))
}
