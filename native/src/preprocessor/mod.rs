mod components;
mod condition;
mod definitions;
mod dependencies;
mod factor;
mod location;
mod macros;
mod maxima;
mod names;
mod scoped;
mod search;
mod spelling;
mod structure;
mod tokens;
use crate::util::Source;
use condition::Environment;
use macros::Definition;
pub(crate) use maxima::apply as apply_maxima;
use smtlite::{Bv, Model, Solution};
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

pub(crate) fn has_directive_marker(code: &str, language: &str) -> bool {
    match language {
        "c" | "cpp" => code.contains('#') || code.contains("%:"),
        "csharp" => code.contains('#'),
        _ => false,
    }
}

pub fn visit(
    source: &Source<'_>,
    language: &str,
    measure: &mut impl FnMut(&Projection, bool) -> Result<factor::Scores, String>,
) -> Result<Option<factor::Totals>, String> {
    let code = source.code;
    let Some(headers) = headers(source, language)? else {
        return Ok(None);
    };
    let layout = source.declaration_layout(language == "csharp");
    let structure = structure::Structure::read(&layout, &headers, language)?;
    let mut search = Search {
        code,
        language,
        headers: &headers,
        live: dependencies::required(&headers, &structure, |i| structure.relevant[i]),
        group_end_lines: group_end_lines(&headers),
        held: Default::default(),
        remaining: 256 * 1024 * 1024,
        used_regions: false,
    };
    let fixed = vec![None; headers.len()];
    let all = vec![0; headers.len()];
    let Solution::Sat(empty) = smtlite::Solver::new().check() else {
        unreachable!()
    };
    let empty = vec![&empty; headers.len()];
    let (_, baseline) = search
        .explore(
            Component {
                owners: &all,
                index: 0,
                baseline: &empty,
                fixed: &fixed,
            },
            false,
            |_| Ok(true),
        )?
        .ok_or("no feasible preprocessor configuration")?;
    factor::prove(&structure, &mut search, &baseline, &fixed, measure).map(Some)
}

pub(crate) struct Projection {
    pub text: String,
    pub conditions: Vec<(usize, bool)>,
    /// Each entry of `conditions` as its directive's line, its `#endif` line, and its value.
    pub condition_lines: Vec<(usize, usize, bool)>,
}

const WORK_LIMIT: &str =
    "preprocessor configuration analysis exceeded its work limit before proving the maximum";

struct Search<'a> {
    code: &'a str,
    language: &'a str,
    headers: &'a [Header],
    live: Vec<bool>,
    group_end_lines: Vec<usize>,
    remaining: usize,
    used_regions: bool,
    held: BTreeMap<String, bool>,
}

impl Search<'_> {
    fn explore(
        &mut self,
        component: Component<'_>,
        mut first: bool,
        mut visit: impl FnMut(&Projection) -> Result<bool, String>,
    ) -> Result<Option<(bool, Model)>, String> {
        let mut env = Environment::new(self.language, &self.held)?;
        let mut paths = search::Paths::default();
        loop {
            self.charge_projection()?;
            let mut path = Vec::new();
            let answer = env
                .solver
                .check_assumptions_with_budget(&paths.assumptions, 100_000);
            match answer {
                Solution::Unknown => return Err(
                    "could not establish the maximum complexity across preprocessor configurations"
                        .into(),
                ),
                Solution::Sat(model) => {
                    if let Some(source) = project(
                        self,
                        &mut env,
                        (!first).then_some(&model),
                        &mut path,
                        component,
                        &[],
                    )? {
                        if visit(&source)? {
                            return Ok(Some((first, model)));
                        }
                    }
                }
                Solution::Unsat => {}
            }
            first = false;
            if !paths.advance(path) {
                return Ok(None);
            }
        }
    }
    fn projection_cost(&self) -> usize {
        self.code.len().max(65536)
    }

    fn charge_projection(&mut self) -> Result<(), String> {
        self.remaining = self
            .remaining
            .checked_sub(self.projection_cost())
            .ok_or(WORK_LIMIT)?;
        Ok(())
    }
}

// code-gauge-allow functionNcss -- the directive match validates nesting while preserving source offsets
fn headers(source: &Source<'_>, language: &str) -> Result<Option<Vec<Header>>, String> {
    let mut headers = Vec::new();

    let mut depth = 0_usize;
    let mut conditional = false;
    let starts: Vec<_> = std::iter::once(0)
        .chain(source.code.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    for (range, name, argument) in source.directives(language == "csharp") {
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
    if language != "csharp" {
        headers = definitions::combine_flag_writers(source.code, headers);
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

// code-gauge-allow functionNcss -- conditional selection and macro definitions share the active arm in source order
// code-gauge-allow functionCognitiveComplexity -- conditional selection and macro definitions share the active arm in source order
fn project(
    search: &Search<'_>,
    env: &mut Environment,
    model: Option<&Model>,
    path: &mut Vec<Bv>,
    component: Component,
    pinned: &[Option<bool>],
) -> Result<Option<Projection>, String> {
    let code = search.code;
    let mut mapping = location::Mapping::default();
    let mut conditions = Vec::new();
    let mut condition_lines = Vec::new();
    let mut result = String::with_capacity(code.len());
    let mut state = Active {
        active: true,
        stack: Vec::new(),
        definitions: BTreeMap::new(),
    };
    let mut end = 0;
    let mut evaluated = BTreeMap::new();
    let mut names = names::Names::default();
    for (i, (header, &owner)) in search.headers.iter().zip(component.owners).enumerate() {
        let mut ignored = Vec::new();
        let model = if component.index == owner {
            model.unwrap_or(component.baseline[i])
        } else {
            component.baseline[i]
        };
        let path = if component.index == owner {
            &mut *path
        } else {
            &mut ignored
        };
        append(&mut result, &code[end..header.range.start], state.active);
        let csharp = env.csharp;
        let value = std::cell::RefCell::new(|text| env.select(text, model, path, &mut evaluated));
        let resolve = std::cell::RefCell::new(|parts: &[spelling::Part]| {
            names.resolve(parts, search.headers, &mut |text| {
                value.borrow_mut()(text)?.ok_or_else(|| "invalid symbolic macro name".into())
            })
        });
        let lookup = |parts: &[spelling::Part]| resolve.borrow_mut()(parts);
        let select = |expr: &[String],
                      defs: &macros::Definitions<'_>,
                      enabled: bool|
         -> Result<Option<bool>, String> {
            if !enabled || !search.live[i] {
                return Ok(Some(false));
            }
            if let Some(&Some(value)) = pinned.get(i) {
                conditions.push((header.range.start, value));
                condition_lines.push((header.line, search.group_end_lines[i], value));
                return Ok(Some(value));
            }
            let site = location::Site {
                cpp: search.language == "cpp",
                mapping: &mapping,
                header,
                lookup: &lookup,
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
                condition_lines.push((header.line, search.group_end_lines[i], value));
            }
            Ok(selected)
        };
        let Some(keep) = state.apply(&header.directive, select)? else {
            return Ok(None);
        };
        if let Some(valid) = mapping.apply(header, &state, search.language == "cpp", &lookup)? {
            if value.borrow_mut()(valid)? != Some(true) {
                return Ok(None);
            }
        }
        if component.fixed[i].is_some_and(|expected| expected != state.active) {
            return Ok(None);
        }
        append(&mut result, &code[header.range.clone()], keep);
        end = header.range.end;
    }
    append(&mut result, &code[end..], state.active);
    Ok(Some(Projection {
        text: result,
        conditions,
        condition_lines,
    }))
}

/// The line of the `#endif` closing the group of each `#if`/`#elif` header, by header index.
fn group_end_lines(headers: &[Header]) -> Vec<usize> {
    let mut ends = vec![0; headers.len()];
    let mut open = Vec::<Vec<usize>>::new();
    for (i, header) in headers.iter().enumerate() {
        match header.directive {
            Directive::If(_) => open.push(vec![i]),
            Directive::Elif(_) => open.last_mut().unwrap().push(i),
            Directive::End => {
                for j in open.pop().unwrap() {
                    ends[j] = header.line;
                }
            }
            _ => {}
        }
    }
    ends
}

struct Active<'a> {
    active: bool,
    stack: Vec<Arm>,
    definitions: macros::Definitions<'a>,
}

impl<'a> Active<'a> {
    fn apply(
        &mut self,
        directive: &'a Directive,
        mut select: impl FnMut(
            &[String],
            &macros::Definitions<'a>,
            bool,
        ) -> Result<Option<bool>, String>,
    ) -> Result<Option<bool>, String> {
        let mut keep = false;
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
                self.active = group.parent && !group.taken;
                group.taken = true;
            }
            Directive::End => self.active = self.stack.pop().unwrap().parent,
            Directive::Define(definition) if self.active => {
                self.definitions
                    .insert(definition.name.as_str(), Some(definition));
                keep = true;
            }
            Directive::Undef(key) if self.active => {
                self.definitions.insert(key.as_str(), None);
                keep = true;
            }
            Directive::Error if self.active => return Ok(None),
            _ => {}
        }
        Ok(Some(keep))
    }
}

fn append(result: &mut String, code: &str, active: bool) {
    if active {
        result.push_str(code);
    } else {
        for c in code.chars() {
            if matches!(c, '\r' | '\n') {
                result.push(c);
            } else {
                result.extend(std::iter::repeat_n(' ', c.len_utf16()));
            }
        }
    }
}
