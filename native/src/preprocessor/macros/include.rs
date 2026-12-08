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
    if !matches!(token.text.as_str(), "__has_include" | "__has_include_next")
        || local.contains_key(token.text.as_str())
        || !input.front().is_some_and(|t| t.text == "(")
    {
        return Ok(None);
    }
    input.pop_front();
    let direct = input.front().is_some_and(|t| t.text == "<");
    let mut arg = operand(input, direct)?;
    if !direct {
        arg = rescan(arg, local, work, depth + 1, site)?.into();
    }
    let mut spelling = String::from(&token.text);
    for (i, t) in arg.iter().enumerate() {
        if i != 0 && t.spaced {
            spelling.push(' ');
        }
        spelling.push_str(&t.text);
    }
    let mut key = String::new();
    for b in spelling.bytes() {
        write!(key, "{b:02x}").unwrap();
    }
    Ok(Some(Token::new(format!(r#""header available"("{key}")"#))))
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
    Err("unterminated header availability query".into())
}
