use std::collections::BTreeMap;

use crate::cpp::Tokens;

pub struct Definition {
    pub name: String,
    parameters: Option<Vec<String>>,
    replacement: Vec<String>,
}

pub type Definitions<'a> = BTreeMap<&'a str, Option<&'a Definition>>;

impl Definition {
    pub fn parse(text: &str, csharp: bool) -> Result<Self, String> {
        let end = text
            .find(|c: char| !c.is_alphanumeric() && c != '_')
            .unwrap_or(text.len());
        let (name, rest) = text.split_at(end);
        let (parameters, body) = if let Some(rest) = rest.strip_prefix('(') {
            let (parameters, body) = rest
                .split_once(')')
                .ok_or("unterminated preprocessor parameter list")?;
            (
                Some(
                    parameters
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect(),
                ),
                body,
            )
        } else {
            (None, rest)
        };
        Ok(Self {
            name: name.into(),
            parameters,
            replacement: tokens(if csharp { "1" } else { body }),
        })
    }
}

pub fn tokens(text: &str) -> Vec<String> {
    Tokens::new(text)
        .map(|(_, token)| token)
        .filter(|t| !t.trim().is_empty() && !t.starts_with("//") && !t.starts_with("/*"))
        .map(str::to_owned)
        .collect()
}

// code-gauge-allow functionNcss -- macro substitution must advance the same input cursor past function arguments
pub fn expand(
    input: &[String],
    local: &Definitions<'_>,
    disabled: &mut Vec<String>,
) -> Result<Vec<String>, String> {
    let mut output = Vec::new();
    let mut i = 0;
    while let Some(token) = input.get(i) {
        i += 1;
        if token == "defined" {
            expand_defined(input, &mut i, local, &mut output)?;
            continue;
        }
        let Some(definition) = local.get(token.as_str()) else {
            output.push(token.clone());
            continue;
        };
        let Some(definition) = definition.filter(|_| !disabled.contains(token)) else {
            output.push("0".into());
            continue;
        };
        let replacement = if let Some(parameters) = &definition.parameters {
            if !input.get(i).is_some_and(|s| s == "(") {
                output.push("0".into());
                continue;
            }
            let (args, next) = arguments(input, i + 1)?;
            i = next;
            substitute(&definition.replacement, parameters, &args)?
        } else {
            definition.replacement.clone()
        };
        if disabled.len() >= 128 {
            return Err("preprocessor macro expansion depth exceeded".into());
        }
        disabled.push(token.clone());
        output.extend(expand(&replacement, local, disabled)?);
        if output.len() > 65_536 {
            return Err("preprocessor macro expansion token limit exceeded".into());
        }
        disabled.pop();
    }
    Ok(output)
}

fn arguments(input: &[String], start: usize) -> Result<(Vec<Vec<String>>, usize), String> {
    let mut args = Vec::new();
    let mut current = Vec::new();
    let mut depth = 0;
    for (i, t) in input.iter().enumerate().skip(start) {
        match t.as_str() {
            "(" => depth += 1,
            ")" if depth == 0 => {
                args.push(current);
                return Ok((args, i + 1));
            }
            ")" => depth -= 1,
            "," if depth == 0 => {
                args.push(std::mem::take(&mut current));
                continue;
            }
            _ => {}
        }
        current.push(t.clone());
    }
    Err("unterminated preprocessor macro invocation".into())
}

fn expand_defined(
    input: &[String],
    i: &mut usize,
    local: &Definitions,
    output: &mut Vec<String>,
) -> Result<(), String> {
    let parens = input.get(*i).is_some_and(|t| t == "(");
    *i += usize::from(parens);
    let name = input.get(*i).ok_or("missing identifier after defined")?;
    *i += 1;
    if parens {
        if !input.get(*i).is_some_and(|t| t == ")") {
            return Err("unterminated defined expression".into());
        }
        *i += 1;
    }
    if let Some(definition) = local.get(name.as_str()) {
        output.push(u8::from(definition.is_some()).to_string());
    } else {
        output.extend([
            "defined".to_string(),
            "(".to_string(),
            name.clone(),
            ")".to_string(),
        ]);
    }
    Ok(())
}

fn substitute(
    body: &[String],
    parameters: &[String],
    args: &[Vec<String>],
) -> Result<Vec<String>, String> {
    let mut replacement = Vec::new();
    for t in body {
        if let Some(n) = parameters.iter().position(|p| p == t) {
            replacement.extend(
                args.get(n)
                    .ok_or("missing preprocessor macro argument")?
                    .iter()
                    .cloned(),
            );
        } else {
            replacement.push(t.clone());
        }
    }
    Ok(replacement)
}
