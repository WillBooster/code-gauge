mod invocation;

use super::{
    location::Site,
    spelling::{Part, Word},
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::cpp::{identifier_value, Tokens};
use std::borrow::Cow;

#[derive(PartialEq)]
pub struct Definition {
    pub name: String,
    parameters: Option<Vec<String>>,
    variadic: bool,
    pub(super) replacement: Vec<String>,
    spacing: Vec<bool>,
    source: Option<Vec<String>>,
}

pub type Definitions<'a> = BTreeMap<&'a str, Option<&'a Definition>>;

impl Definition {
    pub(super) fn is_function_like(&self) -> bool {
        self.parameters.is_some()
    }

    pub(super) fn retain_spelling(&mut self, argument: &str) {
        if !self.replacement.is_empty() {
            let raw = tokens(argument);
            if let Some(start) = raw.len().checked_sub(self.replacement.len()) {
                if raw[start..] != self.replacement {
                    self.source = Some(raw[start..].to_vec());
                }
            }
        }
    }

    pub fn parse(text: &str, csharp: bool) -> Result<Self, String> {
        let (_, name) = Tokens::new(text)
            .next()
            .filter(|(_, word)| crate::cpp::identifier(word))
            .ok_or("missing macro name in preprocessor definition")?;
        let rest = &text[name.len()..];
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
            source: None,
            name: name.into(),
            parameters,
            spacing: spacing(if csharp { "1" } else { body }),
            replacement: tokens(if csharp { "1" } else { body }),
        })
    }
}

pub(super) fn normalize_source(text: &str) -> Cow<'_, str> {
    if !text.contains('\\') {
        return Cow::Borrowed(text);
    }
    let mut result = String::with_capacity(text.len());
    for (_, token) in Tokens::new(text) {
        result.push_str(&identifier_value(token));
    }
    Cow::Owned(result)
}

pub fn tokens(text: &str) -> Vec<String> {
    Tokens::new(text)
        .map(|(_, token)| token)
        .filter(|t| !t.trim().is_empty() && !t.starts_with("//") && !t.starts_with("/*"))
        .map(str::to_owned)
        .collect()
}

pub(super) fn spacing(text: &str) -> Vec<bool> {
    let mut end = None;
    Tokens::new(text)
        .filter(|(_, t)| !t.trim().is_empty() && !t.starts_with("//") && !t.starts_with("/*"))
        .map(|(start, t)| {
            let space = end.is_some_and(|previous| start > previous);
            end = Some(start + t.len());
            space
        })
        .collect()
}

#[derive(Clone)]
struct Token {
    text: String,
    original: Option<Vec<Part>>,
    hidden: BTreeSet<String>,
    spaced: bool,
    line: usize,
    spelling: Option<Vec<Part>>,
}

impl Token {
    fn at_invocation(&mut self, line: usize, hidden: &BTreeSet<String>) {
        if self.line == 0 {
            self.line = line;
        }
        self.hidden.extend(hidden.iter().cloned());
    }

    fn resolve_spelling(&mut self, site: Option<&Site<'_>>) -> Result<(), String> {
        if let (Some(site), Some(parts)) = (site, self.spelling.as_ref()) {
            if identifier_spelling(parts) || quoted_spelling(parts) {
                self.text = (site.lookup)(parts)?;
            }
        }
        Ok(())
    }

    fn expand_builtin(&mut self, site: Option<&Site<'_>>) {
        if let Some(site) = site.filter(|_| {
            self.text == "__LINE__"
                && self
                    .spelling
                    .as_ref()
                    .is_none_or(|p| identifier_spelling(p))
        }) {
            if let Some(flag) = site.used_line {
                flag.set(true);
            }
            match site.mapping.number(self.line) {
                Part::Text(text) => {
                    self.text = text;
                    self.spelling = None;
                }
                part => self.spelling = Some(vec![part]),
            }
        }
    }

    fn source_parts(&self) -> Cow<'_, [Part]> {
        match self.original.as_ref().or(self.spelling.as_ref()) {
            Some(parts) => Cow::Borrowed(parts),
            None => Cow::Owned(vec![Part::Text(self.text.clone())]),
        }
    }

    fn new(source: String) -> Self {
        let (text, original) = match identifier_value(&source) {
            Cow::Owned(value) => (value, Some(vec![Part::Text(source)])),
            Cow::Borrowed(_) => (source, None),
        };
        Self {
            text,
            original,
            hidden: BTreeSet::new(),
            spaced: false,
            line: 0,
            spelling: None,
        }
    }
}

fn identifier_spelling(parts: &[Part]) -> bool {
    matches!(parts.first(),Some(Part::Text(prefix)) if crate::cpp::identifier(prefix))
}

fn quoted_spelling(parts: &[Part]) -> bool {
    matches!(parts.first(),Some(Part::Text(prefix)) if prefix.starts_with('"'))
}

#[derive(Clone, Copy)]
pub(super) struct ExpandScope<'a, 'def> {
    pub(super) local: &'a Definitions<'def>,
    pub(super) opaque: Option<&'a BTreeSet<&'a str>>,
}

pub fn expand(
    input: &[String],
    local: &Definitions<'_>,
    c: bool,
    site: Option<&Site<'_>>,
) -> Result<Vec<Word>, String> {
    expand_with_opaque(input, local, None, c, site)
}

pub fn expand_with_opaque(
    input: &[String],
    local: &Definitions<'_>,
    opaque: Option<&BTreeSet<&str>>,
    c: bool,
    site: Option<&Site<'_>>,
) -> Result<Vec<Word>, String> {
    let scope = ExpandScope { local, opaque };
    let mut work = 65_536;
    let input = input
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let raw = site
                .and_then(|s| s.header.raw_tokens.as_ref())
                .and_then(|words| words.get(i));
            let mut token = Token::new(raw.unwrap_or(t).clone());
            if let Some(site) = site {
                token.spaced = site.header.token_spacing.get(i).copied().unwrap_or(false);
                token.line = site
                    .header
                    .token_lines
                    .get(i)
                    .copied()
                    .unwrap_or(site.header.line);
            }
            token
        })
        .collect();
    Ok(rescan(input, scope, &mut work, 0, site)?
        .into_iter()
        .map(|t| {
            if let Some(parts) = t.spelling {
                if !identifier_spelling(&parts) && !quoted_spelling(&parts) {
                    return Word::Pasted(parts);
                }
            }
            Word::Text(if local.contains_key(t.text.as_str()) {
                match (t.text.as_str(), c) {
                    ("true", true) => "(__STDC_VERSION__ >= 202311L)".into(),
                    ("true", false) => "1".into(),
                    _ => "0".into(),
                }
            } else {
                t.text
            })
        })
        .collect())
}

// code-gauge-allow functionNcss -- suppressed macros and replacement tokens advance the same input stream
fn rescan(
    mut input: VecDeque<Token>,
    scope: ExpandScope<'_, '_>,
    work: &mut usize,
    depth: usize,
    site: Option<&Site<'_>>,
) -> Result<Vec<Token>, String> {
    if depth > 128 {
        return Err("preprocessor macro expansion depth exceeded".into());
    }
    let mut output = Vec::new();
    while let Some(mut token) = input.pop_front() {
        *work = work
            .checked_sub(1)
            .ok_or("preprocessor macro expansion token limit exceeded")?;
        token.resolve_spelling(site)?;
        if token.text == "defined" {
            expand_defined(&mut input, scope.local, &mut output, site)?;
            continue;
        }
        if let Some(query) = invocation::expand(&token, &mut input, scope, work, depth, site)? {
            output.push(query);
            continue;
        }
        let Some(def) = scope.local.get(token.text.as_str()).filter(|_| {
            token
                .spelling
                .as_ref()
                .is_none_or(|p| identifier_spelling(p))
        }) else {
            token.expand_builtin(site);
            output.push(token);
            continue;
        };
        let Some(def) = def.filter(|_| !token.hidden.contains(&token.text)) else {
            output.push(token);
            continue;
        };
        let (args, mut hidden, line) = if def.parameters.is_some() {
            if !input.front().is_some_and(|t| t.text == "(") {
                output.push(token);
                continue;
            }
            input.pop_front();
            let (args, close) = arguments(&mut input, def)?;
            let mut hidden = token.hidden;
            hidden.retain(|s| close.hidden.contains(s));
            (args, hidden, close.line)
        } else {
            (Vec::new(), token.hidden, token.line)
        };
        let mut substitution = Substitution {
            parameters: def.parameters.as_deref().unwrap_or_default(),
            args: &args,
            expanded: BTreeMap::new(),
            scope,
            work,
            depth,
            site,
        };
        let replacement = substitution.replace(
            def.source.as_deref().unwrap_or(&def.replacement),
            &def.spacing,
            def.variadic,
        )?;
        hidden.insert(token.text);
        insert_replacement(&mut input, replacement, token.spaced, line, &hidden, *work)?;
    }
    Ok(output)
}

fn insert_replacement(
    input: &mut VecDeque<Token>,
    mut replacement: Vec<Token>,
    spaced: bool,
    line: usize,
    hidden: &BTreeSet<String>,
    work: usize,
) -> Result<(), String> {
    let mut gap = false;
    replacement.retain_mut(|t| {
        t.spaced |= gap;
        gap = t.text.is_empty() && t.spaced;
        !t.text.is_empty()
    });
    if let Some(first) = replacement.first_mut() {
        first.spaced = spaced;
    } else {
        gap |= spaced;
    }
    if let Some(next) = input.front_mut() {
        next.spaced |= gap;
    }
    if replacement.len() > work {
        return Err("preprocessor macro expansion token limit exceeded".into());
    }
    for mut token in replacement.into_iter().rev() {
        token.at_invocation(line, hidden);
        input.push_front(token);
    }
    Ok(())
}

fn arguments(
    input: &mut VecDeque<Token>,
    definition: &Definition,
) -> Result<(Vec<Vec<Token>>, Token), String> {
    let mut args = vec![Vec::new()];
    let arity = definition.parameters.as_ref().unwrap().len();
    let mut depth = 0;
    while let Some(t) = input.pop_front() {
        match t.text.as_str() {
            "(" => depth += 1,
            ")" if depth == 0 => {
                if definition.variadic && args.len() < arity {
                    args.push(Vec::new());
                }
                return Ok((args, t));
            }
            ")" => depth -= 1,
            "," if depth == 0 && (!definition.variadic || args.len() < arity) => {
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
    site: Option<&Site<'_>>,
) -> Result<(), String> {
    let parens = input.front().is_some_and(|t| t.text == "(");
    if parens {
        input.pop_front();
    }
    let mut name = input
        .pop_front()
        .ok_or("missing identifier after defined")?;
    name.resolve_spelling(site)?;
    if parens && !input.pop_front().is_some_and(|t| t.text == ")") {
        return Err("unterminated defined expression".into());
    }
    if let Some(def) = local.get(name.text.as_str()) {
        output.push(Token::new(u8::from(def.is_some()).to_string()));
    } else if site.is_some() && name.text == "__LINE__" {
        output.push(Token::new("1".into()));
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

struct Substitution<'a, 'definitions> {
    site: Option<&'a Site<'a>>,
    parameters: &'a [String],
    args: &'a [Vec<Token>],
    expanded: BTreeMap<usize, Vec<Token>>,
    scope: ExpandScope<'a, 'definitions>,
    work: &'a mut usize,
    depth: usize,
}

impl Substitution<'_, '_> {
    fn replace(
        &mut self,
        mut body: &[String],
        spaces: &[bool],
        variadic: bool,
    ) -> Result<Vec<Token>, String> {
        let mut result = Vec::new();
        let len = body.len();
        let mut paste = false;
        while let Some((word, rest)) = body.split_first() {
            let index = len - body.len();
            body = rest;
            if matches!(word.as_str(), "##" | "%:%:") {
                paste = true;
                continue;
            }
            let (mut replacement, skip) =
                self.replacement(word, rest, &spaces[index + 1..], variadic, paste)?;
            body = &rest[skip..];
            if replacement.is_empty() {
                replacement.push(Token::new(String::new()));
            }
            replacement[0].spaced = spaces[index];
            let mut replacement = replacement.into_iter();
            if paste {
                paste_pair(&mut result, replacement.next())?;
                paste = false;
            }
            result.extend(replacement);
            if result.len() > *self.work {
                return Err("preprocessor macro expansion token limit exceeded".into());
            }
        }
        Ok(result)
    }

    fn replacement(
        &mut self,
        word: &str,
        rest: &[String],
        spaces: &[bool],
        variadic: bool,
        paste: bool,
    ) -> Result<(Vec<Token>, usize), String> {
        if matches!(word, "#" | "%:") {
            if let Some(param) = rest.first().filter(|p| {
                self.parameters
                    .iter()
                    .any(|name| name == identifier_value(p).as_ref())
            }) {
                return Ok((vec![stringify(&self.operand(param, true)?)], 1));
            }
        }
        if word == "__VA_OPT__" && variadic {
            let (contents, tail) = optional_tokens(rest)?;
            return Ok((
                self.optional(contents, &spaces[1..1 + contents.len()])?,
                rest.len() - tail.len(),
            ));
        }
        Ok((
            self.operand(
                word,
                paste
                    || rest
                        .first()
                        .is_some_and(|t| matches!(t.as_str(), "##" | "%:%:")),
            )?,
            0,
        ))
    }

    fn optional(&mut self, contents: &[String], spaces: &[bool]) -> Result<Vec<Token>, String> {
        if self.argument(self.parameters.len() - 1, false)?.is_empty() {
            Ok(Vec::new())
        } else {
            self.replace(contents, spaces, false)
        }
    }

    fn operand(&mut self, word: &str, raw: bool) -> Result<Vec<Token>, String> {
        match self
            .parameters
            .iter()
            .position(|p| p == identifier_value(word).as_ref())
        {
            Some(index) => self.argument(index, raw),
            None => Ok(vec![Token::new(word.to_owned())]),
        }
    }

    fn argument(&mut self, index: usize, raw: bool) -> Result<Vec<Token>, String> {
        let tokens = self
            .args
            .get(index)
            .ok_or("missing preprocessor macro argument")?;
        if raw {
            return Ok(tokens.clone());
        }
        expand_argument(
            tokens,
            self.expanded.entry(index),
            self.scope,
            self.work,
            self.depth,
            self.site,
        )
    }
}

fn stringify(tokens: &[Token]) -> Token {
    let mut parts = Vec::new();
    let mut text = String::from("\"");
    for (i, token) in tokens.iter().enumerate() {
        if i != 0 && token.spaced {
            text.push(' ');
        }
        let escape = token.text.contains(['"', '\'']);
        for part in token.source_parts().iter() {
            match part {
                Part::Text(s) => append_quoted(&mut text, s, escape),
                Part::Decimal(_) => {
                    parts.push(Part::Text(std::mem::take(&mut text)));
                    parts.push(part.clone());
                }
            }
        }
    }
    text.push('"');
    let mut token = Token::new(text.clone());
    parts.push(Part::Text(text));
    token.spelling = Some(parts);
    token
}

fn append_quoted(result: &mut String, token: &str, escape: bool) {
    for c in token.chars() {
        if escape && matches!(c, '\\' | '"') {
            result.push('\\');
        }
        result.push(c);
    }
}

fn optional_tokens(body: &[String]) -> Result<(&[String], &[String]), String> {
    let Some((open, contents)) = body.split_first() else {
        return Err("missing __VA_OPT__ operand".into());
    };
    if open != "(" {
        return Err("missing opening parenthesis after __VA_OPT__".into());
    }
    let mut depth = 0;
    for (i, token) in contents.iter().enumerate() {
        match token.as_str() {
            ")" if depth == 0 => return Ok((&contents[..i], &contents[i + 1..])),
            ")" => depth -= 1,
            "(" => depth += 1,
            _ => {}
        }
    }
    Err("unterminated __VA_OPT__ operand".into())
}

fn expand_argument(
    raw: &[Token],
    cached: std::collections::btree_map::Entry<usize, Vec<Token>>,
    scope: ExpandScope<'_, '_>,
    work: &mut usize,
    depth: usize,
    site: Option<&Site<'_>>,
) -> Result<Vec<Token>, String> {
    use std::collections::btree_map::Entry;
    Ok(match cached {
        Entry::Occupied(entry) => entry.get().clone(),
        Entry::Vacant(entry) => entry
            .insert(rescan(
                raw.iter().cloned().collect(),
                scope,
                work,
                depth + 1,
                site,
            )?)
            .clone(),
    })
}

fn paste_pair(output: &mut [Token], rhs: Option<Token>) -> Result<(), String> {
    let lhs = output.last_mut().ok_or("missing left token at ##")?;
    let rhs = rhs.ok_or("missing right token at ##")?;
    if lhs.original.is_some() || rhs.original.is_some() {
        let mut parts = lhs.source_parts().into_owned();
        append_parts(&mut parts, rhs.source_parts().into_owned());
        lhs.original = Some(parts);
    }
    if lhs.spelling.is_some() || rhs.spelling.is_some() {
        let parts = lhs
            .spelling
            .get_or_insert_with(|| vec![Part::Text(lhs.text.clone())]);
        append_parts(
            parts,
            rhs.spelling
                .unwrap_or_else(|| vec![Part::Text(rhs.text.clone())]),
        );
    }
    lhs.text.push_str(&rhs.text);
    if lhs.spelling.is_none() && crate::cpp::identifier(&lhs.text) {
        lhs.spelling = Some(vec![Part::Text(lhs.text.clone())]);
    }
    lhs.hidden.retain(|s| rhs.hidden.contains(s));
    Ok(())
}

fn append_parts(parts: &mut Vec<Part>, suffix: Vec<Part>) {
    for part in suffix {
        match (parts.last_mut(), part) {
            (Some(Part::Text(previous)), Part::Text(text)) => previous.push_str(&text),
            (_, part) => parts.push(part),
        }
    }
}
