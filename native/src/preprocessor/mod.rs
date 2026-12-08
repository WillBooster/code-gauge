mod components;
mod condition;
mod macros;
mod maxima;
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
}

struct Header {
    range: Range<usize>,
    directive: Directive,
}

struct Component<'a> {
    owners: &'a [usize],
    index: usize,
    baseline: &'a Model,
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
    functions: &[crate::types::FunctionMetrics],
    measure: &mut impl FnMut(usize, &str) -> Result<(), String>,
) -> Result<bool, String> {
    let code = source.code;
    let Some(headers) = headers(source, language)? else {
        return Ok(false);
    };
    let owners = components::components(&headers, functions);
    let mut remaining_work = 256 * 1024 * 1024_usize;
    for component in 0..=owners.iter().copied().max().unwrap_or(0) {
        visit_component(
            code,
            language,
            &headers,
            &owners,
            component,
            &mut remaining_work,
            measure,
        )?;
    }
    Ok(true)
}

// code-gauge-allow functionParameterCount -- each component shares the source, directives, work budget, and result collector
fn visit_component(
    code: &str,
    language: &str,
    headers: &[Header],
    owners: &[usize],
    component: usize,
    remaining_work: &mut usize,
    measure: &mut impl FnMut(usize, &str) -> Result<(), String>,
) -> Result<(), String> {
    let mut env = Environment::new(language)?;
    let Solution::Sat(baseline) = env.solver.check() else {
        return Err("no baseline preprocessor configuration".into());
    };
    let mut has_configuration = false;
    loop {
        let model =
            match env.solver.check_with_budget(100_000) {
                Solution::Unsat => break,
                Solution::Unknown => return Err(
                    "could not establish the maximum complexity across preprocessor configurations"
                        .into(),
                ),
                Solution::Sat(model) => model,
            };
        // Even independent switches can select exponentially many distinct source texts.
        *remaining_work = remaining_work.checked_sub(code.len().max(65536)).ok_or("preprocessor configuration analysis exceeded its work limit before proving the maximum")?;
        let mut path = Vec::new();
        if let Some(projected) = project(
            code,
            headers,
            &mut env,
            &model,
            &mut path,
            Component {
                owners,
                index: component,
                baseline: &baseline,
            },
        )? {
            measure(component, &projected)?;
            has_configuration = true;
        }
        if path.is_empty() {
            break;
        }
        env.solver.assert(exclude(path));
    }
    if !has_configuration {
        return Err("no feasible preprocessor configuration".into());
    }
    Ok(())
}

// code-gauge-allow functionNcss -- the directive match validates nesting while preserving source offsets
fn headers(source: &Source<'_>, language: &str) -> Result<Option<Vec<Header>>, String> {
    let mut headers = Vec::new();

    let mut depth = 0_usize;
    let mut conditional = false;
    for (range, name, argument) in source.directives(language == "csharp") {
        let name = name.as_str();
        let argument = argument.trim();
        let directive = match name {
            "if" | "ifdef" | "ifndef" | "elif" | "elifdef" | "elifndef" => {
                let value = match name {
                    "if" | "elif" => macros::tokens(argument),
                    "ifdef" | "elifdef" => defined_tokens(argument, false)?,
                    _ => defined_tokens(argument, true)?,
                };
                if name.starts_with("if") {
                    depth += 1;
                    conditional = true;
                    Directive::If(value)
                } else if depth > 0 {
                    Directive::Elif(value)
                } else {
                    return Ok(None);
                }
            }
            "else" if depth > 0 => Directive::Else,
            "endif" if depth > 0 => {
                depth -= 1;
                Directive::End
            }
            "define" => Directive::Define(Definition::parse(argument, language == "csharp")?),
            "undef" => Directive::Undef(directive_identifier(argument)?.into()),
            "error" => Directive::Error,
            _ => continue,
        };
        headers.push(Header { range, directive });
    }
    if !conditional || depth != 0 {
        return Ok(None);
    }
    Ok(Some(headers))
}

fn directive_identifier(argument: &str) -> Result<&str, String> {
    let first = crate::cpp::Tokens::new(argument)
        .next()
        .map(|(_, t)| t)
        .unwrap_or("");
    if first.starts_with(|c: char| c == '_' || c.is_alphabetic()) {
        Ok(first)
    } else {
        Err("missing preprocessor identifier".into())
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
    code: &str,
    headers: &[Header],
    env: &mut Environment,
    model: &Model,
    path: &mut Vec<Bv>,
    component: Component,
) -> Result<Option<String>, String> {
    let mut result = String::with_capacity(code.len());
    let mut active = true;
    let mut stack: Vec<Arm> = Vec::new();
    let mut definitions = BTreeMap::new();
    let mut end = 0;
    let mut evaluated = BTreeMap::new();
    for (header, &owner) in headers.iter().zip(component.owners) {
        let mut ignored = Vec::new();
        let (model, path) = if component.index == owner {
            (model, &mut *path)
        } else {
            (component.baseline, &mut ignored)
        };
        append(&mut result, &code[end..header.range.start], active);
        let mut keep = false;
        match &header.directive {
            Directive::If(expr) => {
                let selected = if active {
                    let Some(value) =
                        env.select(expr, &definitions, model, path, &mut evaluated)?
                    else {
                        return Ok(None);
                    };
                    value
                } else {
                    false
                };
                stack.push(Arm {
                    parent: active,
                    taken: selected,
                });
                active = selected;
            }
            Directive::Elif(expr) => {
                let group = stack.last_mut().unwrap();
                active = if group.parent && !group.taken {
                    let Some(value) =
                        env.select(expr, &definitions, model, path, &mut evaluated)?
                    else {
                        return Ok(None);
                    };
                    value
                } else {
                    false
                };
                group.taken |= active;
            }
            Directive::Else => {
                let group = stack.last_mut().unwrap();
                active = group.parent && !group.taken;
                group.taken = true;
            }
            Directive::End => active = stack.pop().unwrap().parent,
            Directive::Define(definition) if active => {
                definitions.insert(definition.name.as_str(), Some(definition));
                keep = true;
            }
            Directive::Undef(key) if active => {
                definitions.insert(key.as_str(), None);
                keep = true;
            }
            Directive::Error if active => return Ok(None),
            _ => {}
        }
        append(&mut result, &code[header.range.clone()], keep);
        end = header.range.end;
    }
    append(&mut result, &code[end..], active);
    Ok(Some(result))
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

fn exclude(mut path: Vec<Bv>) -> Bv {
    while path.len() > 1 {
        path = path
            .chunks(2)
            .map(|p| {
                if p.len() == 1 {
                    p[0].clone()
                } else {
                    p[0].and(&p[1])
                }
            })
            .collect();
    }
    path.pop().unwrap().not()
}
