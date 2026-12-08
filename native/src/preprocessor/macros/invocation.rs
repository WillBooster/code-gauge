use super::{rescan, Definitions, Site, Token};
use std::collections::VecDeque;
use std::fmt::Write;

pub(super) fn expand(
    token: &Token,
    input: &mut VecDeque<Token>,
    local: &Definitions,
    work: &mut usize,
    depth: usize,
    site: Option<&Site>,
) -> Result<Option<Token>, String> {
    let name = token.text.as_str();
    if !input.front().is_some_and(|t| t.text == "(") || local.contains_key(name) || site.is_none() {
        return Ok(None);
    }
    if matches!(name, "__has_include" | "__has_include_next") {
        input.pop_front();
        let direct = input.front().is_some_and(|t| t.text == "<");
        let mut arg = operand(input, direct)?;
        if !direct {
            arg = rescan(arg, local, work, depth + 1, site)?.into();
        }
        return Ok(Some(header_query(name, &arg, site)?));
    }
    if matches!(name, "__has_c_attribute" | "__has_cpp_attribute")
        || !crate::cpp::identifier(name)
        || site.is_some_and(|s| s.cpp && super::super::tokens::cpp_operator(name) != name)
    {
        return Ok(None);
    }
    input.pop_front();
    let arg = operand(input, false)?;
    let key = external_key(name, arg, local, work, depth, site)?;
    Ok(Some(Token::new(format!(
        r#""external macro"({name},"{}")"#,
        hex(&key)
    ))))
}

fn external_key(
    name: &str,
    arg: VecDeque<Token>,
    local: &Definitions,
    work: &mut usize,
    depth: usize,
    site: Option<&Site>,
) -> Result<String, String> {
    let mut key = String::from(name);
    append_tokens(&mut key, &arg);
    if arg
        .iter()
        .any(|t| local.contains_key(t.text.as_str()) || t.text == "__LINE__")
    {
        let expanded = rescan(arg, local, work, depth + 1, site)?;
        key.push('|');
        append_tokens(&mut key, &expanded);
    }
    Ok(key)
}

fn append_tokens<'a>(key: &mut String, tokens: impl IntoIterator<Item = &'a Token>) {
    for token in tokens {
        key.push('[');
        for part in token.source_parts().iter() {
            let (kind, text) = match part {
                super::Part::Decimal(expr) => ("line", expr),
                super::Part::Text(text) => ("text", text),
            };
            write!(key, "{kind}{}:{text}", text.len()).unwrap();
        }
        key.push(']');
    }
}

fn header_query(name: &str, arg: &VecDeque<Token>, site: Option<&Site>) -> Result<Token, String> {
    let mut spelling = String::from(name);
    for (i, t) in arg.iter().enumerate() {
        if i != 0 && t.spaced {
            spelling.push(' ');
        }
        match t.original.as_deref() {
            Some([super::Part::Text(text)]) => spelling.push_str(text),
            Some(parts) if let Some(site) = site => spelling.push_str(&(site.lookup)(parts)?),
            _ => spelling.push_str(&t.text),
        }
    }
    Ok(Token::new(format!(
        r#""header available"("{}")"#,
        hex(&spelling)
    )))
}

fn hex(text: &str) -> String {
    let mut key = String::with_capacity(text.len() * 2);
    for b in text.bytes() {
        write!(key, "{b:02x}").unwrap();
    }
    key
}

fn operand(input: &mut VecDeque<Token>, angle: bool) -> Result<VecDeque<Token>, String> {
    let mut result = VecDeque::new();
    let mut nested = 0;
    let mut header = angle;
    while let Some(t) = input.pop_front() {
        if header {
            header = t.text != ">";
        } else {
            match t.text.as_str() {
                ")" if nested == 0 => return Ok(result),
                ")" => nested -= 1,
                "(" => nested += 1,
                _ => {}
            }
        }
        result.push_back(t);
    }
    Err("unterminated preprocessor call".into())
}
