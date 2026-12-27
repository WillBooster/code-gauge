mod components;
mod condition;
mod conditionals;
mod covering;
mod dependencies;
mod location;
mod macros;
mod names;
mod search;
mod spelling;
mod structure;
mod symbolic;
mod tokens;
pub(crate) use conditionals::Conditional;
pub(crate) use covering::{Coverage, Space};

use crate::util::Source;
use condition::Environment;
use macros::Definition;
use smtlite::{Bv, Model, Solution};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::ops::Range;

enum Directive {
    If(Vec<String>),
    Elif(Vec<String>),
    Else,
    End,
    Define(Definition),
    Undef(String),
    Error,
    Line(Vec<String>),
}

struct Header {
    line: usize,
    next_line: usize,
    token_lines: Vec<usize>,
    token_spacing: Vec<bool>,
    raw_tokens: Option<Vec<String>>,
    /// The condition of an `#if` or `#elif`, as written apart from comments.
    condition: Option<String>,
    range: Range<usize>,
    directive: Directive,
}

#[derive(Clone, Copy)]
struct Component<'a> {
    owners: &'a [usize],
    index: usize,
    baseline: &'a [&'a Model],
    fixed: &'a [Option<bool>],
}

struct Arm {
    parent: bool,
    taken: bool,
}

/// The code one configuration compiles, as decisions about the directives of its file.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Selection {
    /// Whether the code after each directive, up to the next one, is active.
    regions: Vec<bool>,
    /// The start of each `#if` or `#elif` the configuration evaluates, with its value.
    pub conditions: Vec<(usize, bool)>,
}

impl Selection {
    /// Whether the code after header `header`, up to the next header, is active.
    pub fn active(&self, header: usize) -> bool {
        self.regions[header]
    }
}

/// The conditional directives of a C, C++, or C# file.
pub(crate) struct Directives<'a> {
    code: &'a str,
    language: &'a str,
    headers: Vec<Header>,
    /// Every directive line, conditional or not, with its line terminator.
    lines: Vec<Range<usize>>,
    /// The work units left for every search over these directives.
    budget: Cell<usize>,
}

pub(crate) fn has_directive_marker(code: &str, language: &str) -> bool {
    match language {
        "c" | "cpp" => code.contains('#') || code.contains("%:"),
        "csharp" => code.contains('#'),
        _ => false,
    }
}

/// Reads the directives of `source`, or returns `None` when no conditional directive selects code
/// or the conditional structure is malformed.
pub(crate) fn read<'a>(
    source: &Source<'a>,
    language: &'a str,
) -> Result<Option<Directives<'a>>, String> {
    if !has_directive_marker(source.code, language) {
        return Ok(None);
    }
    let directives = source.directives(language == "csharp");
    let lines = directives
        .iter()
        .map(|(range, _, _)| range.clone())
        .collect();
    let Some(headers) = headers(source, directives, language)? else {
        return Ok(None);
    };
    Ok(Some(Directives {
        code: source.code,
        language,
        headers,
        lines,
        budget: Cell::new(WORK_LIMIT),
    }))
}

/// Bounds the configuration search identically in every environment.
const WORK_LIMIT: usize = 256 * 1024 * 1024;
const NO_FEASIBLE_ERROR: &str = "no feasible preprocessor configuration";
const WORK_LIMIT_ERROR: &str =
    "preprocessor configuration analysis exceeded its work limit before covering every feasible configuration";
const SOLVER_UNKNOWN_ERROR: &str =
    "could not decide which preprocessor configurations are feasible";
const SOLVER_DECISION_COST: usize = 64;
const SOLVER_TIERS: [u64; 3] = [1_000, 10_000, 100_000];

pub(super) fn solve_all_tiers(
    solver: &smtlite::Solver,
    constraints: &[Bv],
    tiers: &[u64],
    budget: &Cell<usize>,
) -> Result<Solution, String> {
    solve_tiers(tiers, budget, |tier| {
        solver.check_all_with_budget(constraints, tier)
    })
}

pub(super) fn solve_with_budget(
    solver: &smtlite::Solver,
    assumptions: &[Bv],
    budget: &Cell<usize>,
) -> Result<Solution, String> {
    solve_tiers(&SOLVER_TIERS, budget, |tier| {
        solver.check_assumptions_with_budget(assumptions, tier)
    })
}

fn solve_tiers(
    tiers: &[u64],
    budget: &Cell<usize>,
    mut check: impl FnMut(u64) -> Solution,
) -> Result<Solution, String> {
    for &tier in tiers {
        let cost = (tier as usize).saturating_mul(SOLVER_DECISION_COST);
        let remaining = budget.get().checked_sub(cost).ok_or(WORK_LIMIT_ERROR)?;
        budget.set(remaining);
        let answer = check(tier);
        if !matches!(answer, Solution::Unknown) {
            return Ok(answer);
        }
    }
    Ok(Solution::Unknown)
}

impl Directives<'_> {
    fn search(&self, live: Vec<bool>) -> Search<'_> {
        Search {
            language: self.language,
            headers: &self.headers,
            live,
            budget: &self.budget,
        }
    }

    /// The text of the configuration `selection` for measuring it: the original with the inactive
    /// arms and every directive line blanked, keeping line breaks and UTF-16 offsets. A
    /// `#define`, `#undef`, `#include`, or `#pragma` line in a braceless `if` or `else` body would
    /// otherwise end that body in the parse.
    pub fn text(&self, selection: &Selection) -> String {
        let code = self.code;
        let mut hidden: Vec<Range<usize>> = self.lines.clone();
        hidden.extend(self.inactive_regions(std::slice::from_ref(selection)));
        hidden.sort_unstable_by_key(|range| range.start);
        let mut text = String::with_capacity(code.len());
        let mut end = 0;
        for range in hidden {
            let start = range.start.max(end);
            if start >= range.end {
                continue;
            }
            text.push_str(&code[end..start]);
            for c in code[start..range.end].chars() {
                if matches!(c, '\r' | '\n') {
                    text.push(c);
                } else {
                    text.extend(std::iter::repeat_n(' ', c.len_utf16()));
                }
            }
            end = range.end;
        }
        text.push_str(&code[end..]);
        text
    }

    pub fn inactive_regions<'a>(
        &'a self,
        selections: &'a [Selection],
    ) -> impl Iterator<Item = Range<usize>> + 'a {
        self.headers
            .iter()
            .enumerate()
            .filter_map(move |(i, header)| {
                if selections.iter().any(|selection| selection.active(i)) {
                    return None;
                }
                let end = self
                    .headers
                    .get(i + 1)
                    .map_or(self.code.len(), |next| next.range.start);
                Some(header.range.end..end)
            })
    }
}

struct Search<'a> {
    language: &'a str,
    headers: &'a [Header],
    live: Vec<bool>,
    budget: &'a Cell<usize>,
}

impl Search<'_> {
    fn baseline_for(&mut self, owners: &[usize], index: usize) -> Result<Model, String> {
        let count = self.headers.len();
        let fixed = vec![None; count];
        let Solution::Sat(empty) = smtlite::Solver::new().check() else {
            unreachable!()
        };
        let empty = vec![&empty; count];
        let saved = std::mem::replace(
            &mut self.live,
            owners.iter().map(|&owner| owner == index).collect(),
        );
        let result = self.explore(Component {
            owners,
            index,
            baseline: &empty,
            fixed: &fixed,
        });
        self.live = saved;
        result?.ok_or_else(|| NO_FEASIBLE_ERROR.into())
    }

    /// Projects the configuration that assigns each header the model of its component.
    fn project_with(
        &mut self,
        models: &[&Model],
        owners: &[usize],
    ) -> Result<Option<Selection>, String> {
        self.charge_projection()?;
        let fixed = vec![None; self.headers.len()];
        let mut env = Environment::new(self.language)?;
        project(
            self,
            &mut env,
            None,
            None,
            Component {
                owners,
                index: usize::MAX,
                baseline: models,
                fixed: &fixed,
            },
        )
    }

    /// The model of the first feasible configuration of the component, which the search finds by
    /// enumerating the values of the conditions depth first.
    fn explore(&mut self, component: Component<'_>) -> Result<Option<Model>, String> {
        let mut env = Environment::new(self.language)?;
        let mut paths = search::Paths::default();
        loop {
            self.charge_projection()?;
            let mut path = Vec::new();
            let answer = solve_with_budget(&env.solver, &paths.assumptions, self.budget)?;
            match answer {
                Solution::Unknown => return Err(SOLVER_UNKNOWN_ERROR.into()),
                Solution::Sat(model) => {
                    if project(self, &mut env, Some(&model), Some(&mut path), component)?.is_some()
                    {
                        return Ok(Some(model));
                    }
                }
                Solution::Unsat => {}
            }
            if !paths.advance(path) {
                return Ok(None);
            }
        }
    }

    fn projection_cost(&self) -> usize {
        self.headers.len().saturating_mul(256).max(65_536)
    }

    fn charge_projection(&mut self) -> Result<(), String> {
        let remaining = self
            .budget
            .get()
            .checked_sub(self.projection_cost())
            .ok_or(WORK_LIMIT_ERROR)?;
        self.budget.set(remaining);
        Ok(())
    }
}

// code-gauge-allow functionNcss -- the directive match validates nesting while preserving source offsets
fn headers(
    source: &Source<'_>,
    directives: Vec<(Range<usize>, String, String)>,
    language: &str,
) -> Result<Option<Vec<Header>>, String> {
    let mut headers = Vec::new();

    let mut depth = 0_usize;
    let mut conditional = false;
    let starts: Vec<_> = std::iter::once(0)
        .chain(source.code.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    for (range, name, argument) in directives {
        let name = name.as_str();
        let original = argument.trim();
        let normalized = macros::normalize_source(original);
        let argument = normalized.as_ref();
        let directive = match name {
            "if" | "ifdef" | "ifndef" => {
                depth += 1;
                conditional = true;
                Directive::If(condition_tokens(name, argument)?)
            }
            "elif" | "elifdef" | "elifndef" if depth > 0 => {
                Directive::Elif(condition_tokens(name, argument)?)
            }
            "elif" | "elifdef" | "elifndef" => return Ok(None),
            "else" if depth > 0 => Directive::Else,
            "endif" if depth > 0 => {
                depth -= 1;
                Directive::End
            }
            "define" => Directive::Define(Definition::parse(argument, language == "csharp")?),
            "undef" => Directive::Undef(directive_identifier(argument)?.into()),
            "error" => Directive::Error,
            "line" if language != "csharp" => Directive::Line(macros::tokens(argument)),
            n if language != "csharp" && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => {
                let mut tokens = vec![n.to_owned()];
                tokens.extend(macros::tokens(argument));
                Directive::Line(tokens)
            }
            _ => continue,
        };
        headers.push(Header::new(
            source,
            range,
            (name, original),
            language,
            &starts,
            directive,
        ));
    }
    if !conditional || depth != 0 {
        return Ok(None);
    }
    Ok(Some(headers))
}

impl Header {
    fn new(
        source: &Source<'_>,
        range: Range<usize>,
        parts: (&str, &str),
        language: &str,
        starts: &[usize],
        mut directive: Directive,
    ) -> Self {
        if language == "csharp" {
            qualify_csharp_symbols(&mut directive);
        }
        let line = starts.partition_point(|p| *p <= range.start);
        let next_line = starts.partition_point(|p| *p <= range.end);
        let (name, argument) = parts;
        let keep_spelling = language != "csharp" && argument.contains('\\');
        let raw_tokens = if keep_spelling && matches!(name, "if" | "elif" | "line") {
            Some(macros::tokens(argument))
        } else {
            None
        };
        if keep_spelling {
            if let Directive::Define(definition) = &mut directive {
                definition.retain_spelling(argument);
            }
        }
        let token_spacing = if matches!(name, "if" | "elif" | "line") {
            macros::spacing(argument)
        } else {
            Vec::new()
        };
        let token_lines = if language != "csharp" && matches!(name, "if" | "elif" | "line") {
            source.directive_token_lines(&range, starts, 2)
        } else {
            Vec::new()
        };
        Header {
            range,
            directive,
            line,
            next_line,
            token_lines,
            token_spacing,
            raw_tokens,
            condition: matches!(name, "if" | "elif").then(|| argument.to_owned()),
        }
    }
}

fn qualify_csharp_symbols(directive: &mut Directive) {
    let qualify = |token: &mut String| {
        if !matches!(token.as_str(), "true" | "false") && crate::cpp::identifier(token) {
            token.insert_str(0, "cs_");
        }
    };
    match directive {
        Directive::If(tokens) | Directive::Elif(tokens) => tokens.iter_mut().for_each(qualify),
        Directive::Define(definition) => qualify(&mut definition.name),
        Directive::Undef(name) => qualify(name),
        _ => {}
    }
}

fn directive_identifier(argument: &str) -> Result<&str, String> {
    let first = crate::cpp::Tokens::new(argument)
        .next()
        .map(|(_, t)| t)
        .unwrap_or("");
    if crate::cpp::identifier(first) {
        Ok(first)
    } else {
        Err("missing preprocessor identifier".into())
    }
}

fn condition_tokens(name: &str, argument: &str) -> Result<Vec<String>, String> {
    match name {
        "if" | "elif" => Ok(macros::tokens(argument)),
        "ifdef" | "elifdef" => defined_tokens(argument, false),
        _ => defined_tokens(argument, true),
    }
}

fn defined_tokens(argument: &str, negative: bool) -> Result<Vec<String>, String> {
    let mut tokens = vec![
        "defined".into(),
        "(".into(),
        directive_identifier(argument)?.into(),
        ")".into(),
    ];
    if negative {
        tokens.insert(0, "!".into());
    }
    Ok(tokens)
}

/// Evaluates the directives under `model` for the component's headers and the baseline for the
/// others, recording on `path` the symbolic value of each condition it decides. Returns `None`
/// for an infeasible configuration or one that contradicts `component.fixed`.
// code-gauge-allow functionNcss -- conditional selection and macro definitions share the active arm in source order
// code-gauge-allow functionCognitiveComplexity -- conditional selection and macro definitions share the active arm in source order
fn project(
    search: &Search<'_>,
    env: &mut Environment,
    model: Option<&Model>,
    mut path: Option<&mut Vec<Bv>>,
    component: Component,
) -> Result<Option<Selection>, String> {
    let mut mapping = location::Mapping::default();
    let mut selection = Selection {
        regions: Vec::with_capacity(search.headers.len()),
        conditions: Vec::new(),
    };
    let mut state = Active {
        active: true,
        stack: Vec::new(),
        definitions: BTreeMap::new(),
    };
    let mut evaluated = BTreeMap::new();
    let mut names = names::Names::default();
    for (i, (header, &owner)) in search.headers.iter().zip(component.owners).enumerate() {
        let model = if component.index == owner {
            model.unwrap_or(component.baseline[i])
        } else {
            component.baseline[i]
        };
        let mut target = if component.index == owner {
            path.as_deref_mut()
        } else {
            None
        };
        let csharp = env.csharp;
        let value = std::cell::RefCell::new(|text| {
            env.select(text, model, target.as_deref_mut(), &mut evaluated)
        });
        let resolve = std::cell::RefCell::new(|parts: &[spelling::Part]| {
            names.resolve(parts, search.headers, &mut |text| {
                value.borrow_mut()(text)?.ok_or_else(|| "invalid symbolic macro name".into())
            })
        });
        let lookup = |parts: &[spelling::Part]| resolve.borrow_mut()(parts);
        let conditions = &mut selection.conditions;
        let select = |expr: &[String],
                      defs: &macros::Definitions<'_>,
                      enabled: bool|
         -> Result<Option<bool>, String> {
            if !enabled || !search.live[i] {
                return Ok(Some(false));
            }
            let site = location::Site {
                cpp: search.language == "cpp",
                mapping: &mapping,
                header,
                lookup: &lookup,
                used_line: None,
            };
            let text = tokens::condition_text(
                expr,
                defs,
                search.language == "cpp",
                csharp,
                (!csharp).then_some(&site),
            )?;
            let selected = value.borrow_mut()(text)?;
            if let Some(value) = selected {
                conditions.push((header.range.start, value));
            }
            Ok(selected)
        };
        if state
            .apply(&header.directive, search.live[i], select)?
            .is_none()
        {
            return Ok(None);
        }
        if let Some(valid) = mapping.apply(header, &state, search.language == "cpp", &lookup)? {
            if value.borrow_mut()(valid)? != Some(true) {
                return Ok(None);
            }
        }
        if component.fixed[i].is_some_and(|expected| expected != state.active) {
            return Ok(None);
        }
        selection.regions.push(state.active);
    }
    Ok(Some(selection))
}

struct Active<'a> {
    active: bool,
    stack: Vec<Arm>,
    definitions: macros::Definitions<'a>,
}

impl<'a> Active<'a> {
    /// Applies `directive`, returning `None` when it makes the configuration infeasible.
    fn apply(
        &mut self,
        directive: &'a Directive,
        live: bool,
        mut select: impl FnMut(
            &[String],
            &macros::Definitions<'a>,
            bool,
        ) -> Result<Option<bool>, String>,
    ) -> Result<Option<()>, String> {
        match directive {
            Directive::If(expr) => {
                let Some(selected) = select(expr, &self.definitions, self.active)? else {
                    return Ok(None);
                };
                self.stack.push(Arm {
                    parent: self.active,
                    taken: selected,
                });
                self.active = selected;
            }
            Directive::Elif(expr) => {
                let group = self.stack.last_mut().unwrap();
                let Some(selected) = select(expr, &self.definitions, group.parent && !group.taken)?
                else {
                    return Ok(None);
                };
                self.active = selected;
                group.taken |= self.active;
            }
            Directive::Else => {
                let group = self.stack.last_mut().unwrap();
                self.active = live && group.parent && !group.taken;
                group.taken = true;
            }
            Directive::End => self.active = self.stack.pop().unwrap().parent,
            Directive::Define(definition) if self.active => {
                self.definitions
                    .insert(definition.name.as_str(), Some(definition));
            }
            Directive::Undef(key) if self.active => {
                self.definitions.insert(key.as_str(), None);
            }
            Directive::Error if live && self.active => return Ok(None),
            _ => {}
        }
        Ok(Some(()))
    }
}
