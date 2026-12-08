use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::cpp::Tokens;

pub struct Definition {
    pub name: String,
    parameters: Option<Vec<String>>,
    variadic: bool,
    pub(super) replacement: Vec<String>,
}

pub type Definitions<'a> = BTreeMap<&'a str, Option<&'a Definition>>;

impl Definition {
    pub fn parse(text: &str, csharp: bool) -> Result<Self, String> {
        let end = text
            .find(|c: char| !c.is_alphanumeric() && c != '_')
            .unwrap_or(text.len());
        let (name, rest) = text.split_at(end);
        let (mut parameters, body) = if let Some(rest) = rest.strip_prefix('(') {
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
                        .collect::<Vec<_>>(),
                ),
                body,
            )
        } else {
            (None, rest)
        };
        let variadic = parameters
            .as_mut()
            .and_then(|p| p.last_mut())
            .is_some_and(|last| {
                if let Some(name) = last.strip_suffix("...") {
                    *last = if name.trim().is_empty() {
                        "__VA_ARGS__".into()
                    } else {
                        name.trim().into()
                    };
                    true
                } else {
                    false
                }
            });
        Ok(Self {
            variadic,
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
        .map(|token| {
            match token {
                "%:%:" => "##",
                "%:" => "#",
                other => other,
            }
            .to_owned()
        })
        .collect()
}

#[derive(Clone)]
struct Token {
    text: String,
    hidden: BTreeSet<String>,
}

impl Token {
    fn new(text: String) -> Self {
        Self {
            text,
            hidden: BTreeSet::new(),
        }
    }
}

pub fn expand(input: &[String], local: &Definitions<'_>) -> Result<Vec<String>, String> {
    let mut work = 65_536;
    let input = input.iter().cloned().map(Token::new).collect();
    Ok(rescan(input, local, &mut work, 0)?
        .into_iter()
        .map(|t| {
            if local.contains_key(t.text.as_str()) {
                "0".into()
            } else {
                t.text
            }
        })
        .collect())
}

// code-gauge-allow functionNcss -- suppressed macros and replacement tokens advance the same input stream
fn rescan(
    mut input: VecDeque<Token>,
    local: &Definitions<'_>,
    work: &mut usize,
    depth: usize,
) -> Result<Vec<Token>, String> {
    if depth > 128 {
        return Err("preprocessor macro expansion depth exceeded".into());
    }
    let mut output = Vec::new();
    while let Some(token) = input.pop_front() {
        *work = work
            .checked_sub(1)
            .ok_or("preprocessor macro expansion token limit exceeded")?;
        if token.text == "defined" {
            expand_defined(&mut input, local, &mut output)?;
            continue;
        }
        let Some(def) = local.get(token.text.as_str()) else {
            output.push(token);
            continue;
        };
        let Some(def) = def.filter(|_| !token.hidden.contains(&token.text)) else {
            output.push(token);
            continue;
        };
        let (args, mut hidden) = if def.parameters.is_some() {
            if !input.front().is_some_and(|t| t.text == "(") {
                output.push(token);
                continue;
            }
            input.pop_front();
            let (args, close) = arguments(&mut input, def)?;
            let mut hidden = token.hidden;
            hidden.retain(|s| close.hidden.contains(s));
            (args, hidden)
        } else {
            (Vec::new(), token.hidden)
        };
        let replacement = substitute(
            &def.replacement,
            def.parameters.as_deref().unwrap_or_default(),
            &args,
            local,
            work,
            depth,
        )?;
        hidden.insert(token.text);
        if replacement.len() > *work {
            return Err("preprocessor macro expansion token limit exceeded".into());
        }
        for mut token in replacement.into_iter().rev() {
            token.hidden.extend(hidden.iter().cloned());
            input.push_front(token);
        }
    }
    Ok(output)
}

fn group_variadic_args(args: &mut Vec<Vec<Token>>, fixed: usize) {
    let rest: Vec<_> = args.drain(fixed.min(args.len())..).collect();
    let mut values = Vec::new();
    for (i, arg) in rest.into_iter().enumerate() {
        if i > 0 {
            values.push(Token::new(",".into()));
        }
        values.extend(arg);
    }
    args.push(values);
}

fn arguments(
    input: &mut VecDeque<Token>,
    definition: &Definition,
) -> Result<(Vec<Vec<Token>>, Token), String> {
    let mut args = vec![Vec::new()];
    let mut depth = 0;
    while let Some(t) = input.pop_front() {
        match t.text.as_str() {
            "(" => depth += 1,
            ")" if depth == 0 => {
                if definition.variadic {
                    group_variadic_args(
                        &mut args,
                        definition.parameters.as_ref().unwrap().len() - 1,
                    );
                }
                return Ok((args, t));
            }
            ")" => depth -= 1,
            "," if depth == 0 => {
                args.push(Vec::new());
                continue;
            }
            _ => {}
        }
        args.last_mut().unwrap().push(t);
    }
    Err("unterminated preprocessor macro invocation".into())
}

fn expand_defined(
    input: &mut VecDeque<Token>,
    local: &Definitions,
    output: &mut Vec<Token>,
) -> Result<(), String> {
    let parens = input.front().is_some_and(|t| t.text == "(");
    if parens {
        input.pop_front();
    }
    let name = input
        .pop_front()
        .ok_or("missing identifier after defined")?;
    if parens && !input.pop_front().is_some_and(|t| t.text == ")") {
        return Err("unterminated defined expression".into());
    }
    if let Some(def) = local.get(name.text.as_str()) {
        output.push(Token::new(u8::from(def.is_some()).to_string()));
    } else {
        output.extend([
            Token::new("defined".into()),
            Token::new("(".into()),
            name,
            Token::new(")".into()),
        ]);
    }
    Ok(())
}

// code-gauge-allow functionCognitiveComplexity -- replacement and pasting use the raw or prescanned argument according to the neighboring tokens
fn substitute(
    body: &[String],
    params: &[String],
    args: &[Vec<Token>],
    local: &Definitions,
    work: &mut usize,
    depth: usize,
) -> Result<Vec<Token>, String> {
    let mut output: Vec<Token> = Vec::new();
    let mut paste = false;
    let mut expanded = BTreeMap::new();
    for (i, word) in body.iter().enumerate() {
        if word == "##" {
            paste = true;
            continue;
        }
        let adjacent = paste || body.get(i + 1).is_some_and(|t| t == "##");
        let mut replacement = if let Some(n) = params.iter().position(|p| p == word) {
            let raw = args.get(n).ok_or("missing preprocessor macro argument")?;
            if adjacent {
                raw.clone()
            } else {
                expand_argument(raw, expanded.entry(n), local, work, depth)?
            }
        } else {
            vec![Token::new(word.clone())]
        };
        if adjacent && replacement.is_empty() {
            replacement.push(Token::new(String::new()));
        }
        let mut replacement = replacement.into_iter();
        if paste {
            paste_pair(&mut output, replacement.next())?;
            paste = false;
        }
        output.extend(replacement);
        if output.len() > *work {
            return Err("preprocessor macro expansion token limit exceeded".into());
        }
    }
    output.retain(|t| !t.text.is_empty());
    Ok(output)
}

fn expand_argument(
    raw: &[Token],
    cached: std::collections::btree_map::Entry<usize, Vec<Token>>,
    local: &Definitions,
    work: &mut usize,
    depth: usize,
) -> Result<Vec<Token>, String> {
    use std::collections::btree_map::Entry;
    Ok(match cached {
        Entry::Occupied(entry) => entry.get().clone(),
        Entry::Vacant(entry) => entry
            .insert(rescan(
                raw.iter().cloned().collect(),
                local,
                work,
                depth + 1,
            )?)
            .clone(),
    })
}

fn paste_pair(output: &mut [Token], rhs: Option<Token>) -> Result<(), String> {
    let lhs = output.last_mut().ok_or("missing left token at ##")?;
    let rhs = rhs.ok_or("missing right token at ##")?;
    lhs.text.push_str(&rhs.text);
    lhs.hidden.retain(|s| rhs.hidden.contains(s));
    Ok(())
}
