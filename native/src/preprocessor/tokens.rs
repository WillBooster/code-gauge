use super::macros::{self, Definitions};

pub(super) fn condition_text(
    tokens: &[String],
    local: &Definitions,
    cpp: bool,
    csharp: bool,
    site: Option<&super::location::Site<'_>>,
) -> Result<String, String> {
    Ok(condition_tokens(tokens, local, None, cpp, csharp, site)?.join(" "))
}

pub(super) fn condition_tokens(
    tokens: &[String],
    local: &Definitions,
    opaque: Option<&std::collections::BTreeSet<&str>>,
    cpp: bool,
    csharp: bool,
    site: Option<&super::location::Site<'_>>,
) -> Result<Vec<String>, String> {
    let mut expanded = macros::expand_with_opaque(tokens, local, opaque, !cpp && !csharp, site)?
        .into_iter()
        .map(|word| word.expression(cpp))
        .collect::<Result<Vec<_>, _>>()?;
    let query = if cpp {
        "__has_cpp_attribute"
    } else {
        "__has_c_attribute"
    };
    if !csharp && expanded.iter().any(|t| t == query) {
        expanded = attribute_queries(&expanded, query, opaque)?;
    }
    if cpp {
        for token in &mut expanded {
            if let Some(replacement) = normalize_cpp_token(token) {
                *token = replacement;
            }
        }
    }
    Ok(expanded)
}

fn attribute_queries(
    tokens: &[String],
    query: &str,
    opaque: Option<&std::collections::BTreeSet<&str>>,
) -> Result<Vec<String>, String> {
    let mut rest = tokens;
    let mut result = Vec::new();
    while let Some((first, tail)) = rest.split_first() {
        rest = tail;
        if first == query {
            if let Some((name, consumed)) = attribute_name(tail) {
                if opaque.is_some_and(|o| tail[..consumed].iter().any(|t| o.contains(t.as_str()))) {
                    return Err("opaque macro in attribute query".into());
                }
                result.push(format!(r#""attribute support"("{query}({name})")"#));
                rest = &tail[consumed..];
                continue;
            }
        }
        result.push(first.clone());
    }
    Ok(result)
}

fn attribute_name(tokens: &[String]) -> Option<(String, usize)> {
    use crate::cpp::identifier;
    match tokens {
        [open, scope, separator, name, close, ..]
            if open == "("
                && close == ")"
                && separator == "::"
                && identifier(scope)
                && identifier(name) =>
        {
            Some((format!("{scope}::{name}"), 5))
        }
        [open, name, close, ..] if open == "(" && close == ")" && identifier(name) => {
            Some((name.clone(), 3))
        }
        _ => None,
    }
}

fn normalize_cpp_token(token: &str) -> Option<String> {
    if token.contains('{') {
        let (prefix, quoted) = token.split_once('\'')?;
        if !matches!(prefix, "" | "u" | "U" | "u8" | "L") {
            return None;
        }
        let values = character_values(quoted.strip_suffix('\'')?)?;
        let mut normalized = String::from(prefix);
        normalized.push('\'');
        for value in values {
            use std::fmt::Write;
            write!(normalized, "\\x{value:x}").unwrap();
        }
        normalized.push('\'');
        return Some(normalized);
    }
    let spelling = cpp_operator(token);
    (spelling != token).then(|| spelling.to_string())
}

pub(super) fn cpp_operator(token: &str) -> &str {
    match token {
        "and" => "&&",
        "or" => "||",
        "not" => "!",
        "not_eq" => "!=",
        "compl" => "~",
        "bitand" => "&",
        "bitor" => "|",
        "xor" => "^",
        other => other,
    }
}

pub(super) fn character_values(mut content: &str) -> Option<Vec<u64>> {
    let mut values = Vec::new();
    while let Some(c) = content.chars().next() {
        content = &content[c.len_utf8()..];
        let value = if c == '\\' {
            let end = escape_length(content)?;
            let (escape, rest) = content.split_at(end);
            content = rest;
            escape_value(escape)?
        } else {
            u64::from(c)
        };
        values.push(value);
    }
    Some(values)
}

fn escape_length(s: &str) -> Option<usize> {
    let first = s.chars().next()?;
    if matches!(first, 'x' | 'o' | 'u' | 'N') && s.as_bytes().get(1) == Some(&b'{') {
        return Some(s.find('}')? + 1);
    }
    Some(match first {
        'u' => s.get(..5)?.len(),
        'U' => s.get(..9)?.len(),
        'x' => 1 + s[1..].bytes().take_while(u8::is_ascii_hexdigit).count(),
        '0'..='7' => s
            .bytes()
            .take(3)
            .take_while(|c| matches!(c, b'0'..=b'7'))
            .count(),
        c => c.len_utf8(),
    })
}

fn escape_value(escaped: &str) -> Option<u64> {
    if let Some((prefix, digits)) = escaped.strip_suffix('}').and_then(|s| s.split_once('{')) {
        return delimited_escape(prefix, digits);
    }
    Some(match escaped {
        "a" => 7,
        "b" => 8,
        "t" => 9,
        "n" => 10,
        "v" => 11,
        "f" => 12,
        "r" => 13,
        "\\" | "'" | "\"" | "?" => u64::from(escaped.as_bytes()[0]),
        s if s.starts_with(['x', 'u', 'U']) => u64::from_str_radix(&s[1..], 16).ok()?,
        s if s.len() <= 3 => u64::from_str_radix(s, 8).ok()?,
        _ => return None,
    })
}

fn delimited_escape(prefix: &str, digits: &str) -> Option<u64> {
    match prefix {
        "N" => unicode_names2::character(digits).map(u64::from),
        "o" => u64::from_str_radix(digits, 8).ok(),
        "x" | "u" => u64::from_str_radix(digits, 16).ok(),
        _ => None,
    }
}
