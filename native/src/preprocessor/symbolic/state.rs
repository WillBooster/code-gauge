use super::super::macros::{Definition, Definitions};
use smtlite::Bv;
use std::collections::{BTreeMap, BTreeSet};

pub(super) const MAX_MACRO_CASES: usize = 32;
pub(super) const MAX_BV_CHAIN: usize = 512;

pub(super) struct SymArm<'a> {
    pub(super) parent: Bv,
    pub(super) active: Bv,
    pub(super) taken: Bv,
    pub(super) has_else: bool,
    pub(super) pre_macros: BTreeMap<&'a str, MacroState<'a>>,
    pub(super) nested_writes: BTreeSet<&'a str>,
    pub(super) arm_writes: Vec<(Bv, BTreeMap<&'a str, MacroBinding<'a>>)>,
}

impl<'a> SymArm<'a> {
    pub(super) fn record_write(
        &mut self,
        name: &'a str,
        binding: MacroBinding<'a>,
        current: Option<&MacroState<'a>>,
    ) {
        if self.nested_writes.contains(name) {
            return;
        }
        self.pre_macros
            .entry(name)
            .or_insert_with(|| current.cloned().unwrap_or_else(MacroState::external));
        if let Some((_, writes)) = self.arm_writes.last_mut() {
            writes.insert(name, binding);
        }
    }

    pub(super) fn move_cost(&self, child: &Self) -> usize {
        child
            .pre_macros
            .len()
            .saturating_add(child.nested_writes.len().min(self.nested_writes.len()))
    }

    pub(super) fn merge_child(&mut self, mut child: Self) {
        if child.nested_writes.len() > self.nested_writes.len() {
            std::mem::swap(&mut self.nested_writes, &mut child.nested_writes);
        }
        self.nested_writes.extend(child.nested_writes);
        self.nested_writes.extend(child.pre_macros.into_keys());
    }

    pub(super) fn exhaustive_arms(&self, name: &'a str) -> Option<Vec<(Bv, MacroBinding<'a>)>> {
        if self.nested_writes.contains(name) {
            return None;
        }
        self.arm_writes
            .iter()
            .filter(|(guard, _)| guard.as_const() != Some(0))
            .map(|(guard, writes)| Some((guard.clone(), *writes.get(name)?)))
            .collect()
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum MacroBinding<'a> {
    External,
    Undef,
    Defined(&'a Definition),
}

#[derive(Clone)]
pub(super) struct MacroCase<'a> {
    pub(super) guard: Bv,
    pub(super) origin_parent: Option<Bv>,
    pub(super) excluded_parents: Vec<Bv>,
    pub(super) binding: MacroBinding<'a>,
}

#[derive(Clone)]
pub(super) struct MacroState<'a> {
    pub(super) cases: Vec<MacroCase<'a>>,
    pub(super) chain: usize,
}

impl<'a> MacroState<'a> {
    pub(super) fn external() -> Self {
        Self {
            cases: vec![MacroCase {
                guard: Bv::val(1, 1),
                origin_parent: None,
                excluded_parents: Vec::new(),
                binding: MacroBinding::External,
            }],
            chain: 0,
        }
    }

    pub(super) fn update(
        &mut self,
        guard: &Bv,
        origin_parent: Option<&Bv>,
        binding: MacroBinding<'a>,
    ) -> bool {
        if guard.as_const() == Some(0) {
            return true;
        }
        if guard.as_const() == Some(1) {
            self.cases = vec![MacroCase {
                guard: Bv::val(1, 1),
                origin_parent: None,
                excluded_parents: Vec::new(),
                binding,
            }];
            self.chain = 0;
            return true;
        }
        exclude_guard(&mut self.cases, guard);
        merge_case(&mut self.cases, guard, origin_parent, binding);
        self.chain += 1;
        self.cases.len() <= MAX_MACRO_CASES && self.chain <= MAX_BV_CHAIN
    }

    pub(super) fn collapse_exhaustive(
        mut pre: Self,
        parent: &Bv,
        arms: &[(Bv, MacroBinding<'a>)],
    ) -> Self {
        if parent.as_const() == Some(1) {
            pre.cases.clear();
            pre.chain = 0;
        } else {
            exclude_guard(&mut pre.cases, parent);
            pre.chain += 1;
        }
        for (guard, binding) in arms {
            if guard.as_const() != Some(0) {
                merge_case(&mut pre.cases, guard, Some(parent), *binding);
                pre.chain += 1;
            }
        }
        pre
    }

    pub(super) fn is_conditional(&self) -> bool {
        self.cases.len() > 1
    }

    pub(super) fn single_binding(&self) -> Option<MacroBinding<'a>> {
        (self.cases.len() == 1).then(|| self.cases[0].binding)
    }
}

fn exclude_guard(cases: &mut Vec<MacroCase<'_>>, guard: &Bv) {
    let not_g = guard.not();
    for case in cases.iter_mut() {
        if case
            .origin_parent
            .as_ref()
            .is_some_and(|origin| origin.ptr_eq(guard))
        {
            case.guard = Bv::val(0, 1);
            continue;
        }
        case.guard = case.guard.and(&not_g);
        if !case.excluded_parents.iter().any(|p| p.ptr_eq(guard)) {
            case.excluded_parents.push(guard.clone());
        }
    }
    cases.retain(|c| c.guard.as_const() != Some(0));
}

fn merge_case<'a>(
    cases: &mut Vec<MacroCase<'a>>,
    guard: &Bv,
    origin_parent: Option<&Bv>,
    binding: MacroBinding<'a>,
) {
    if let Some(existing) = cases.iter_mut().find(|c| c.binding == binding) {
        existing.guard = existing.guard.or(guard);
        existing.excluded_parents.clear();
        let same_origin = existing
            .origin_parent
            .as_ref()
            .zip(origin_parent)
            .is_some_and(|(a, b)| a.ptr_eq(b));
        if !same_origin {
            existing.origin_parent = None;
        }
        return;
    }
    cases.push(MacroCase {
        guard: guard.clone(),
        origin_parent: origin_parent.cloned(),
        excluded_parents: Vec::new(),
        binding,
    });
}

pub(super) fn build_local<'a>(
    macros: &BTreeMap<&'a str, MacroState<'a>>,
    override_macro: Option<(&'a str, Option<&'a Definition>)>,
    hiding: &BTreeSet<&'a str>,
) -> (Definitions<'a>, BTreeSet<&'a str>) {
    let mut local = Definitions::new();
    let mut opaque = BTreeSet::new();
    for (&name, state) in macros {
        if hiding.contains(name) {
            local.insert(name, None);
            continue;
        }
        match state.single_binding() {
            Some(MacroBinding::Defined(def)) => {
                local.insert(name, Some(def));
            }
            Some(MacroBinding::Undef) => {
                local.insert(name, None);
            }
            Some(MacroBinding::External) => {}
            None => {
                opaque.insert(name);
            }
        }
    }
    if let Some((name, binding)) = override_macro {
        opaque.remove(name);
        match binding {
            Some(def) => {
                local.insert(name, Some(def));
            }
            None => {
                local.remove(name);
            }
        }
    }
    (local, opaque)
}

pub(super) fn has_conditional_in_external_call<'a>(
    macros: &BTreeMap<&'a str, MacroState<'a>>,
    input: &[String],
    local: &Definitions<'a>,
    opaque: &BTreeSet<&'a str>,
) -> bool {
    let mut i = 0;
    while i < input.len() {
        if is_external_call_start(input, i, local, opaque) {
            if let Some(end) = balanced_paren_end(input, i + 1) {
                if input[i + 2..end].iter().any(|t| {
                    macros
                        .get(t.as_str())
                        .is_some_and(MacroState::is_conditional)
                }) {
                    return true;
                }
                i = end + 1;
                continue;
            }
        }
        i += 1;
    }
    false
}

fn is_external_call_start(
    input: &[String],
    i: usize,
    local: &Definitions<'_>,
    opaque: &BTreeSet<&str>,
) -> bool {
    let name = input[i].as_str();
    i + 1 < input.len()
        && input[i + 1] == "("
        && !local.contains_key(name)
        && !opaque.contains(name)
        && name != "defined"
        && crate::cpp::identifier(name)
}

pub(super) fn collect_input_deps(
    input: &[String],
    local: &Definitions<'_>,
    deps: &mut BTreeSet<String>,
) -> bool {
    let mut has_paste = input.iter().any(|t| t == "##" || t == "%:%:");
    let mut queue: Vec<&str> = input
        .iter()
        .map(String::as_str)
        .filter(|t| crate::cpp::identifier(t))
        .collect();
    while let Some(name) = queue.pop() {
        if !deps.insert(name.to_owned()) {
            continue;
        }
        let Some(Some(def)) = local.get(name) else {
            continue;
        };
        has_paste |= def.replacement.iter().any(|t| t == "##" || t == "%:%:");
        queue.extend(
            def.replacement
                .iter()
                .map(String::as_str)
                .filter(|t| crate::cpp::identifier(t) && !deps.contains(*t)),
        );
    }
    has_paste
}

pub(super) fn is_atomic_tokens(tokens: &[String]) -> bool {
    tokens.len() == 1
        || (tokens.first().map(String::as_str) == Some("(")
            && balanced_paren_end(tokens, 0) == Some(tokens.len() - 1))
        || (tokens.len() >= 3
            && crate::cpp::identifier(&tokens[0])
            && tokens[1] == "("
            && balanced_paren_end(tokens, 1) == Some(tokens.len() - 1))
        || (tokens.first().map(String::as_str) == Some("defined") && tokens.len() == 2)
}

pub(super) fn balanced_paren_end(tokens: &[String], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, token) in tokens.iter().enumerate().skip(open) {
        match token.as_str() {
            "(" => depth += 1,
            ")" => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}
