use super::super::condition::{Environment, Resolver, Value, MAX_EXPRESSION_DEPTH};
use super::super::dependencies::defined_operand;
use super::super::location::{self, Site};
use super::super::macros::Definition;
use super::super::spelling::Part;
use super::super::{tokens, Directive, Directives, Header};
use super::state::{
    balanced_paren_end, build_local, collect_input_deps, has_conditional_in_external_call,
    is_atomic_tokens, MacroBinding, MacroCase, MacroState, SymArm, MAX_BV_CHAIN, MAX_MACRO_CASES,
};
use smtlite::{Bv, Solution};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};

const MAX_SYMBOLIC_DEPTH: usize = 64;
const MAX_SYMBOLIC_EVALS: usize = 2_048;
const SYMBOLIC_EVAL_COST: usize = 1_024;

pub(super) struct BuiltComponent {
    pub(super) feasible: Vec<Bv>,
    pub(super) arm_active: BTreeMap<usize, Bv>,
    pub(super) fall_through: BTreeMap<usize, Bv>,
}

pub(super) fn build_component(
    directives: &Directives<'_>,
    owners: &[usize],
    component: usize,
    env: &mut Environment,
) -> Result<Option<BuiltComponent>, String> {
    let mut builder = Builder {
        cpp: directives.language == "cpp",
        csharp: directives.language == "csharp",
        budget: &directives.budget,
        active: Bv::val(1, 1),
        feasible: Vec::new(),
        stack: Vec::new(),
        eval_scope: Vec::new(),
        arm_active: BTreeMap::new(),
        fall_through: BTreeMap::new(),
        macros: BTreeMap::new(),
        value_cache: BTreeMap::new(),
        branch_steps: 0,
        fallback: false,
    };
    for (i, (header, &owner)) in directives.headers.iter().zip(owners).enumerate() {
        if owner != component {
            continue;
        }
        if matches!(header.directive, Directive::Line(_)) {
            return Ok(None);
        }
        builder.step(i, header, env)?;
        if builder.fallback {
            return Ok(None);
        }
    }
    Ok(Some(BuiltComponent {
        feasible: builder.feasible,
        arm_active: builder.arm_active,
        fall_through: builder.fall_through,
    }))
}

struct CachedValue {
    value: Value,
    deps: BTreeSet<String>,
    required_scope: Vec<Bv>,
}

struct EvalContext<'a> {
    header: &'a Header,
    hiding: BTreeSet<&'a str>,
    deps: BTreeSet<String>,
    depth: usize,
    expr_depth: usize,
    eval_steps: usize,
    uncacheable: bool,
    in_compound: bool,
}

struct Builder<'a> {
    cpp: bool,
    csharp: bool,
    budget: &'a Cell<usize>,
    active: Bv,
    feasible: Vec<Bv>,
    stack: Vec<SymArm<'a>>,
    eval_scope: Vec<Bv>,
    arm_active: BTreeMap<usize, Bv>,
    fall_through: BTreeMap<usize, Bv>,
    macros: BTreeMap<&'a str, MacroState<'a>>,
    value_cache: BTreeMap<&'a str, CachedValue>,
    branch_steps: usize,
    fallback: bool,
}

impl<'a> Builder<'a> {
    fn step(
        &mut self,
        index: usize,
        header: &'a Header,
        env: &mut Environment,
    ) -> Result<(), String> {
        match &header.directive {
            Directive::If(expr) => self.start_group(expr, header, env)?,
            Directive::Elif(expr) => self.next_branch(expr, header, env)?,
            Directive::Else => self.else_branch(),
            Directive::End => self.end_group(index),
            Directive::Define(def) => {
                self.write_macro(def.name.as_str(), MacroBinding::Defined(def));
            }
            Directive::Undef(name) => self.write_macro(name.as_str(), MacroBinding::Undef),
            Directive::Error => {
                let constraint = self.active.not();
                if constraint.as_const() != Some(1) {
                    self.feasible.push(constraint);
                }
            }
            Directive::Line(_) => {}
        }
        if matches!(
            header.directive,
            Directive::If(_) | Directive::Elif(_) | Directive::Else
        ) {
            self.arm_active.insert(index, self.active.clone());
        }
        Ok(())
    }

    fn start_group(
        &mut self,
        expr: &[String],
        header: &'a Header,
        env: &mut Environment,
    ) -> Result<(), String> {
        let parent = self.active.clone();
        let selected = self.eval_branch(expr, header, &parent, &parent, false, env)?;
        self.stack.push(SymArm {
            parent,
            active: selected.clone(),
            taken: selected.clone(),
            has_else: false,
            pre_macros: BTreeMap::new(),
            arm_writes: vec![(selected.clone(), BTreeMap::new())],
        });
        self.active = selected;
        Ok(())
    }

    fn next_branch(
        &mut self,
        expr: &[String],
        header: &'a Header,
        env: &mut Environment,
    ) -> Result<(), String> {
        let (parent, taken) = {
            let group = self.stack.last().unwrap();
            if group.arm_writes.len() >= MAX_BV_CHAIN {
                self.fallback = true;
                return Ok(());
            }
            (group.parent.clone(), group.taken.clone())
        };
        let enabled = parent.and(&taken.not());
        let selected = self.eval_branch(expr, header, &parent, &enabled, true, env)?;
        self.active = selected.clone();
        let group = self.stack.last_mut().unwrap();
        group.active = selected.clone();
        group.taken = group.taken.or(&selected);
        group.arm_writes.push((selected, BTreeMap::new()));
        Ok(())
    }

    fn else_branch(&mut self) {
        let group = self.stack.last_mut().unwrap();
        self.active = group.parent.and(&group.taken.not());
        group.active = self.active.clone();
        group.taken = Bv::val(1, 1);
        group.has_else = true;
        group
            .arm_writes
            .push((self.active.clone(), BTreeMap::new()));
    }

    fn end_group(&mut self, index: usize) {
        let group = self.stack.pop().unwrap();
        if group.has_else {
            self.collapse_group_macros(&group);
        } else {
            let ft = group.parent.and(&group.taken.not());
            self.fall_through.insert(index, ft);
        }
        self.active = group.parent;
    }

    fn collapse_group_macros(&mut self, group: &SymArm<'a>) {
        for (&name, pre) in &group.pre_macros {
            let Some(pre) = pre else {
                continue;
            };
            if !group
                .arm_writes
                .iter()
                .all(|(_, writes)| writes.contains_key(name))
            {
                continue;
            }
            let arms: Vec<_> = group
                .arm_writes
                .iter()
                .map(|(guard, writes)| (guard.clone(), writes[name]))
                .collect();
            let collapsed = MacroState::collapse_exhaustive(pre.clone(), &group.parent, &arms);
            if collapsed.cases.len() > MAX_MACRO_CASES || collapsed.chain > MAX_BV_CHAIN {
                self.fallback = true;
            } else {
                self.macros.insert(name, collapsed);
                self.value_cache.retain(|_, c| !c.deps.contains(name));
            }
        }
    }

    fn write_macro(&mut self, name: &'a str, binding: MacroBinding<'a>) {
        self.value_cache.retain(|_, c| !c.deps.contains(name));
        if let Some((last, ancestors)) = self.stack.split_last_mut() {
            for ancestor in ancestors {
                ancestor.pre_macros.insert(name, None);
            }
            last.pre_macros.entry(name).or_insert_with(|| {
                Some(
                    self.macros
                        .get(name)
                        .cloned()
                        .unwrap_or_else(MacroState::external),
                )
            });
            if let Some((_, writes)) = last.arm_writes.last_mut() {
                writes.insert(name, binding);
            }
        }
        let origin_parent = self.stack.last().map(|g| g.parent.clone());
        let ok = self
            .macros
            .entry(name)
            .or_insert_with(MacroState::external)
            .update(&self.active, origin_parent.as_ref(), binding);
        if !ok {
            self.fallback = true;
        }
    }

    fn eval_branch(
        &mut self,
        expr: &[String],
        header: &'a Header,
        parent: &Bv,
        enabled: &Bv,
        is_elif: bool,
        env: &mut Environment,
    ) -> Result<Bv, String> {
        if enabled.as_const() == Some(0) {
            return Ok(Bv::val(0, 1));
        }
        self.eval_scope = self.current_scope(is_elif);
        let mut ctx = EvalContext {
            header,
            hiding: BTreeSet::new(),
            deps: BTreeSet::new(),
            depth: 0,
            expr_depth: 0,
            eval_steps: 0,
            uncacheable: false,
            in_compound: false,
        };
        let val = self.eval_tokens(expr, None, &mut ctx, env)?;
        self.eval_scope.clear();
        if self.fallback {
            return Ok(Bv::val(0, 1));
        }
        let valid = val.expanded.and(&val.valid);
        if valid.as_const() != Some(1) {
            self.record_feasibility(parent, enabled, &valid, env)?;
        }
        let selected = enabled.and(&val.bits.ne(&Bv::val(0, 64)));
        if selected.as_const().is_none() {
            self.branch_steps += 1;
            if self.branch_steps > 2_048 {
                self.fallback = true;
            } else if self.branch_steps.is_multiple_of(512) {
                let gate = env.symbol(&format!("sym_gate {}", self.branch_steps), 1, None);
                self.feasible.push(gate.eq(&selected));
                return Ok(gate);
            }
        }
        Ok(selected)
    }

    fn record_feasibility(
        &mut self,
        parent: &Bv,
        enabled: &Bv,
        valid: &Bv,
        env: &Environment,
    ) -> Result<(), String> {
        let not_valid = valid.not();
        let parent_neg = parent.and(&not_valid);
        let mut is_tautology =
            parent_neg.as_const() == Some(0) || self.quick_unsat(env, &parent_neg)?;
        if !is_tautology && !parent.ptr_eq(enabled) {
            let enabled_neg = enabled.and(&not_valid);
            is_tautology =
                enabled_neg.as_const() == Some(0) || self.quick_unsat(env, &enabled_neg)?;
        }
        if !is_tautology {
            self.feasible.push(enabled.implies(valid));
        }
        Ok(())
    }

    fn case_dead_in_scope(&self, case: &MacroCase<'a>) -> bool {
        case.excluded_parents
            .iter()
            .any(|excl| self.eval_scope.iter().any(|active| active.ptr_eq(excl)))
    }

    fn current_scope(&self, is_elif: bool) -> Vec<Bv> {
        let len = if is_elif {
            self.stack.len().saturating_sub(1)
        } else {
            self.stack.len()
        };
        self.stack[..len].iter().map(|a| a.active.clone()).collect()
    }

    fn charge_budget(&self, cost: usize) -> Result<(), String> {
        let remaining = self
            .budget
            .get()
            .checked_sub(cost)
            .ok_or(super::super::WORK_LIMIT_ERROR)?;
        self.budget.set(remaining);
        Ok(())
    }

    fn quick_unsat(&self, env: &Environment, cond: &Bv) -> Result<bool, String> {
        Ok(matches!(
            super::super::solve_all_tiers(
                &env.solver,
                std::slice::from_ref(cond),
                &[100],
                self.budget
            )?,
            Solution::Unsat
        ))
    }

    fn eval_tokens(
        &mut self,
        input: &[String],
        override_macro: Option<(&'a str, Option<&'a Definition>)>,
        ctx: &mut EvalContext<'a>,
        env: &mut Environment,
    ) -> Result<Value, String> {
        self.charge_budget(SYMBOLIC_EVAL_COST)?;
        ctx.eval_steps += 1;
        if self.fallback || ctx.depth > MAX_SYMBOLIC_DEPTH || ctx.eval_steps > MAX_SYMBOLIC_EVALS {
            self.fallback = true;
            return Ok(Value::invalid());
        }
        let (local, opaque) = build_local(&self.macros, override_macro, &ctx.hiding);
        ctx.uncacheable |= collect_input_deps(input, &local, &mut ctx.deps);
        if has_conditional_in_external_call(&self.macros, input, &local, &opaque) {
            self.fallback = true;
            return Ok(Value::invalid());
        }
        let expanded = self.expand_unconditional(input, ctx, &local, &opaque)?;
        if self.fallback {
            return Ok(Value::invalid());
        }
        let (cleaned, placeholders) = self.resolve_conditional_calls(&expanded, ctx, env)?;
        if self.fallback {
            return Ok(Value::invalid());
        }
        self.eval_parsed(&cleaned, &placeholders, ctx, env)
    }

    fn eval_parsed(
        &mut self,
        cleaned: &[String],
        placeholders: &BTreeMap<String, Value>,
        ctx: &mut EvalContext<'a>,
        env: &mut Environment,
    ) -> Result<Value, String> {
        if ctx.depth > 0 && !is_atomic_tokens(cleaned) {
            if ctx.in_compound {
                self.fallback = true;
                return Ok(Value::invalid());
            }
            ctx.uncacheable = true;
        }
        let text = cleaned.join(" ");
        let Ok((expr, expr_depth)) = env.parse_expression_with_depth(&text) else {
            self.fallback = true;
            return Ok(Value::invalid());
        };
        if ctx.expr_depth + expr_depth > MAX_EXPRESSION_DEPTH {
            self.fallback = true;
            return Ok(Value::invalid());
        }
        let prev_compound = ctx.in_compound;
        ctx.in_compound |= cleaned.len() > 1;
        ctx.depth += 1;
        ctx.expr_depth += expr_depth;
        let mut resolver = SymbolicResolver {
            builder: self,
            placeholders,
            ctx,
        };
        let result = expr.eval_with(env, None, &mut resolver);
        ctx.expr_depth -= expr_depth;
        ctx.depth -= 1;
        ctx.in_compound = prev_compound;
        result
    }

    fn expand_unconditional(
        &mut self,
        input: &[String],
        ctx: &mut EvalContext<'a>,
        local: &super::super::macros::Definitions<'a>,
        opaque: &BTreeSet<&'a str>,
    ) -> Result<Vec<String>, String> {
        let mapping = location::Mapping::default();
        let used_line = Cell::new(false);
        let lookup = |parts: &[Part]| -> Result<String, String> {
            let mut out = String::new();
            for part in parts {
                match part {
                    Part::Text(text) => out.push_str(text),
                    Part::Decimal(_) => return Err("symbolic decimal part".into()),
                }
            }
            Ok(out)
        };
        let site = Site {
            cpp: self.cpp,
            mapping: &mapping,
            header: ctx.header,
            lookup: &lookup,
            used_line: Some(&used_line),
        };
        let result = tokens::condition_tokens(
            input,
            local,
            Some(opaque),
            self.cpp,
            self.csharp,
            (!self.csharp).then_some(&site),
        );
        ctx.uncacheable |= used_line.get();
        match result {
            Ok(expanded) => Ok(expanded),
            Err(_) => {
                self.fallback = true;
                Ok(Vec::new())
            }
        }
    }

    fn resolve_conditional_calls(
        &mut self,
        expanded: &[String],
        ctx: &mut EvalContext<'a>,
        env: &mut Environment,
    ) -> Result<(Vec<String>, BTreeMap<String, Value>), String> {
        let mut cleaned = Vec::with_capacity(expanded.len());
        let mut placeholders = BTreeMap::new();
        let mut i = 0;
        while i < expanded.len() {
            let Some((key, end)) = self.conditional_call_target(expanded, i) else {
                cleaned.push(expanded[i].clone());
                i += 1;
                continue;
            };
            let call_tokens = &expanded[i..=end];
            let prev_compound = ctx.in_compound;
            ctx.in_compound |= expanded.len() > call_tokens.len();
            ctx.depth += 1;
            let val = self.eval_conditional_call(key, call_tokens, ctx, env)?;
            ctx.depth -= 1;
            ctx.in_compound = prev_compound;
            if self.fallback {
                return Ok((Vec::new(), BTreeMap::new()));
            }
            let placeholder = format!("__code_gauge_sym_call_{}", placeholders.len());
            placeholders.insert(placeholder.clone(), val);
            cleaned.push(placeholder);
            i = end + 1;
        }
        Ok((cleaned, placeholders))
    }

    fn conditional_call_target(&self, expanded: &[String], i: usize) -> Option<(&'a str, usize)> {
        let (&key, state) =
            (i + 1 < expanded.len() && expanded[i + 1] == "(" && !defined_operand(expanded, i))
                .then(|| self.macros.get_key_value(expanded[i].as_str()))??;
        let is_target =
            state.is_conditional() || matches!(state.single_binding(), Some(MacroBinding::Undef));
        is_target.then(|| balanced_paren_end(expanded, i + 1).map(|end| (key, end)))?
    }

    fn eval_conditional_call(
        &mut self,
        name: &'a str,
        call_tokens: &[String],
        ctx: &mut EvalContext<'a>,
        env: &mut Environment,
    ) -> Result<Value, String> {
        let cases = self.macros[name].cases.clone();
        ctx.deps.insert(name.to_owned());
        let mut acc: Option<Value> = None;
        for case in cases.iter().rev() {
            if self.case_dead_in_scope(case) {
                continue;
            }
            let mut case_val = match case.binding {
                MacroBinding::Undef => {
                    self.fallback = true;
                    return Ok(Value::invalid());
                }
                MacroBinding::Defined(def) => {
                    self.eval_tokens(call_tokens, Some((name, Some(def))), ctx, env)?
                }
                MacroBinding::External => {
                    self.eval_tokens(call_tokens, Some((name, None)), ctx, env)?
                }
            };
            if self.fallback {
                return Ok(Value::invalid());
            }
            self.simplify_under_guard(env, &case.guard, &mut case_val)?;
            acc = Some(match acc {
                None => case_val,
                Some(prev) => Value::ite(&case.guard, &case_val, &prev),
            });
        }
        Ok(acc.unwrap_or_else(Value::invalid))
    }

    fn simplify_under_guard(
        &self,
        env: &Environment,
        guard: &Bv,
        val: &mut Value,
    ) -> Result<(), String> {
        if val.expanded.as_const() != Some(1) {
            let neg = guard.and(&val.expanded.not());
            if neg.as_const() == Some(0) || self.quick_unsat(env, &neg)? {
                val.expanded = Bv::val(1, 1);
            }
        }
        if val.valid.as_const() != Some(1) {
            let neg = guard.and(&val.valid.not());
            if neg.as_const() == Some(0) || self.quick_unsat(env, &neg)? {
                val.valid = Bv::val(1, 1);
            }
        }
        Ok(())
    }

    fn eval_symbol(
        &mut self,
        name: &str,
        ctx: &mut EvalContext<'a>,
        env: &mut Environment,
    ) -> Result<Value, String> {
        if self.fallback {
            return Ok(Value::invalid());
        }
        let Some((&key, state)) = self.macros.get_key_value(name) else {
            ctx.deps.insert(name.to_owned());
            return env.identifier(name, None);
        };
        ctx.deps.insert(key.to_owned());
        if ctx.hiding.contains(key) {
            return Ok(Value::new(Bv::val(0, 64), false));
        }
        if let Some(cached) = self.cached_symbol(key, &ctx.hiding) {
            ctx.deps.extend(cached.deps);
            return Ok(cached.value);
        }
        let cases = state.cases.clone();
        let mut sub_ctx = EvalContext {
            header: ctx.header,
            hiding: ctx.hiding.clone(),
            deps: BTreeSet::new(),
            depth: ctx.depth,
            expr_depth: ctx.expr_depth,
            eval_steps: ctx.eval_steps,
            uncacheable: false,
            in_compound: ctx.in_compound,
        };
        let result = self.eval_macro_cases(key, &cases, &mut sub_ctx, env)?;
        ctx.eval_steps = sub_ctx.eval_steps;
        ctx.uncacheable |= sub_ctx.uncacheable;
        if self.fallback {
            return Ok(Value::invalid());
        }
        ctx.deps.extend(sub_ctx.deps.iter().cloned());
        if !sub_ctx.uncacheable
            && sub_ctx
                .deps
                .iter()
                .all(|dep| !ctx.hiding.contains(dep.as_str()))
        {
            let mut cache_deps = sub_ctx.deps;
            cache_deps.insert(key.to_owned());
            self.value_cache.insert(
                key,
                CachedValue {
                    value: result.clone(),
                    deps: cache_deps,
                    required_scope: self.eval_scope.clone(),
                },
            );
        }
        Ok(result)
    }

    fn eval_macro_cases(
        &mut self,
        key: &'a str,
        cases: &[MacroCase<'a>],
        ctx: &mut EvalContext<'a>,
        env: &mut Environment,
    ) -> Result<Value, String> {
        let mut acc: Option<Value> = None;
        for case in cases.iter().rev() {
            if self.case_dead_in_scope(case) {
                continue;
            }
            let case_val = self.eval_macro_binding(key, case.binding, ctx, env)?;
            if self.fallback {
                return Ok(Value::invalid());
            }
            acc = Some(match acc {
                None => case_val,
                Some(prev) => Value::ite(&case.guard, &case_val, &prev),
            });
        }
        Ok(acc.unwrap_or_else(|| Value::new(Bv::val(0, 64), false)))
    }

    fn eval_macro_binding(
        &mut self,
        key: &'a str,
        binding: MacroBinding<'a>,
        ctx: &mut EvalContext<'a>,
        env: &mut Environment,
    ) -> Result<Value, String> {
        match binding {
            MacroBinding::Undef => Ok(Value::new(Bv::val(0, 64), false)),
            MacroBinding::External => env.identifier(key, None),
            MacroBinding::Defined(def) if def.is_function_like() => {
                Ok(Value::new(Bv::val(0, 64), false))
            }
            MacroBinding::Defined(def) if def.replacement.is_empty() => {
                self.fallback = true;
                Ok(Value::invalid())
            }
            MacroBinding::Defined(def) => {
                ctx.hiding.insert(key);
                let val = self.eval_tokens(&def.replacement, None, ctx, env)?;
                ctx.hiding.remove(key);
                Ok(val)
            }
        }
    }

    fn cached_symbol(&self, key: &'a str, hiding: &BTreeSet<&'a str>) -> Option<CachedValue> {
        let cached = self.value_cache.get(key)?;
        if cached.deps.iter().any(|dep| hiding.contains(dep.as_str())) {
            return None;
        }
        let scope_ok = cached
            .required_scope
            .iter()
            .all(|req| self.eval_scope.iter().any(|active| active.ptr_eq(req)));
        scope_ok.then(|| CachedValue {
            value: cached.value.clone(),
            deps: cached.deps.clone(),
            required_scope: Vec::new(),
        })
    }

    fn eval_defined(&self, name: &str, deps: &mut BTreeSet<String>, env: &mut Environment) -> Bv {
        deps.insert(name.to_owned());
        let Some((&key, state)) = self.macros.get_key_value(name) else {
            return env.symbol(&format!("defined {name}"), 1, None);
        };
        let mut defined = Bv::val(0, 1);
        for case in &state.cases {
            if self.case_dead_in_scope(case) {
                continue;
            }
            let term = match case.binding {
                MacroBinding::Defined(_) => case.guard.clone(),
                MacroBinding::Undef => Bv::val(0, 1),
                MacroBinding::External => {
                    let ext = env.symbol(&format!("defined {key}"), 1, None);
                    case.guard.and(&ext)
                }
            };
            defined = defined.or(&term);
        }
        defined
    }
}

struct SymbolicResolver<'a, 'b> {
    builder: &'b mut Builder<'a>,
    placeholders: &'b BTreeMap<String, Value>,
    ctx: &'b mut EvalContext<'a>,
}

impl Resolver for SymbolicResolver<'_, '_> {
    fn symbol(&mut self, env: &mut Environment, key: &str) -> Result<Value, String> {
        if let Some(val) = self.placeholders.get(key) {
            return Ok(val.clone());
        }
        self.builder.eval_symbol(key, self.ctx, env)
    }

    fn defined(&mut self, env: &mut Environment, key: &str) -> Result<Bv, String> {
        Ok(self.builder.eval_defined(key, &mut self.ctx.deps, env))
    }
}
