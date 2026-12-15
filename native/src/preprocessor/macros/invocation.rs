use super::{rescan, ExpandScope, Site, Token};
use std::collections::VecDeque;
use std::fmt::Write;

pub(super) fn expand(
    token: &Token,
    input: &mut VecDeque<Token>,
    scope: ExpandScope<'_, '_>,
    work: &mut usize,
    depth: usize,
    site: Option<&Site>,
) -> Result<Option<Token>, String> {
    let Some(site) = site else { return Ok(None) };
    let name = token.text.as_str();
    if !input.front().is_some_and(|t| t.text == "(")
        || scope.local.contains_key(name)
        || scope.opaque.is_some_and(|o| o.contains(name))
    {
        return Ok(None);
    }
    if matches!(name, "__has_include" | "__has_include_next") {
        input.pop_front();
        let direct = input.front().is_some_and(|t| t.text == "<");
        let mut arg = operand(input, direct)?;
        if !direct {
            arg = rescan(arg, scope, work, depth + 1, Some(site))?.into();
            if has_opaque(arg.iter(), scope) {
                return Err("opaque macro in header query".into());
            }
        }
        return Ok(Some(header_query(name, &arg, site)?));
    }
    if matches!(name, "__has_c_attribute" | "__has_cpp_attribute")
        || !crate::cpp::identifier(name)
        || (site.cpp && super::super::tokens::cpp_operator(name) != name)
    {
        return Ok(None);
    }
    input.pop_front();
    let arg = operand(input, false)?;
    let key = external_key(name, arg, scope, work, depth, site)?;
    Ok(Some(Token::new(format!(
        r#""external macro"({name},"{}")"#,
        hex(&key)
    ))))
}

fn external_key(
    name: &str,
    arg: VecDeque<Token>,
    scope: ExpandScope<'_, '_>,
    work: &mut usize,
    depth: usize,
    site: &Site,
) -> Result<String, String> {
    if has_opaque(arg.iter(), scope) {
        return Err("opaque macro in external call".into());
    }
    let raw = argument_key(&arg, site)?;
    let mut key = format!("{name}|{raw}");
    if arg
        .iter()
        .any(|t| scope.local.contains_key(t.text.as_str()) || t.text == "__LINE__")
    {
        let expanded = rescan(arg, scope, work, depth + 1, Some(site))?;
        if has_opaque(expanded.iter(), scope) {
            return Err("opaque macro in external call".into());
        }
        let after = argument_key(&expanded, site)?;
        if after != raw {
            key.push('|');
            key.push_str(&after);
        }
    }
    Ok(key)
}

fn has_opaque<'a>(tokens: impl IntoIterator<Item = &'a Token>, scope: ExpandScope<'_, '_>) -> bool {
    scope
        .opaque
        .is_some_and(|opaque| tokens.into_iter().any(|t| opaque.contains(t.text.as_str())))
}

fn argument_key<'a>(
    tokens: impl IntoIterator<Item = &'a Token>,
    site: &Site,
) -> Result<String, String> {
    let mut key = String::new();
    for (i, t) in tokens.into_iter().enumerate() {
        if i != 0 && t.spaced {
            key.push(' ');
        }
        let mut parts = vec![super::Part::Text("\0argument".into())];
        super::append_parts(&mut parts, t.source_parts().into_owned());
        let text = (site.lookup)(&parts)?;
        write!(key, "{}:{text}", text.len()).unwrap();
    }
    Ok(key)
}

fn header_query(name: &str, arg: &VecDeque<Token>, site: &Site) -> Result<Token, String> {
    let mut parts = vec![super::Part::Text(format!("\0{name}"))];
    for (i, t) in arg.iter().enumerate() {
        if i != 0 && t.spaced {
            super::append_parts(&mut parts, vec![super::Part::Text(" ".into())]);
        }
        super::append_parts(&mut parts, t.source_parts().into_owned());
    }
    let spelling = (site.lookup)(&parts)?;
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
