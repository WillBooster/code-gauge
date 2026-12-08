use regex::Regex;
use std::{borrow::Cow, sync::LazyLock};

pub(super) const UNIVERSAL: &str =
    r"\\(?:u[0-9a-fA-F]{4}|U[0-9a-fA-F]{8}|u\{[0-9a-fA-F]+\}|N\{[A-Za-z0-9\x20-]+\})";

pub(crate) fn identifier(token: &str) -> bool {
    static IDENTIFIER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\A[_\p{XID_Start}]\p{XID_Continue}*\z").unwrap());
    IDENTIFIER.is_match(token)
}

pub(super) fn normalize(token: &str) -> Cow<'_, str> {
    if !token.contains('\\') || token.contains(['"', '\'']) || token.starts_with('/') {
        return Cow::Borrowed(token);
    }
    static ESCAPE: LazyLock<Regex> = LazyLock::new(|| Regex::new(UNIVERSAL).unwrap());
    let mut text = String::new();
    let mut end = 0;
    for m in ESCAPE.find_iter(token) {
        let escape = m.as_str();
        let value = if escape.starts_with(r"\N{") {
            unicode_names2::character(&escape[3..escape.len() - 1])
        } else {
            let digits = escape[2..].trim_start_matches('{').trim_end_matches('}');
            u32::from_str_radix(digits, 16)
                .ok()
                .and_then(char::from_u32)
        };
        let Some(c) = value else {
            return Cow::Borrowed(token);
        };
        text.push_str(&token[end..m.start()]);
        text.push(c);
        end = m.end();
    }
    text.push_str(&token[end..]);
    if end > 0 && identifier(&text) {
        Cow::Owned(text)
    } else {
        Cow::Borrowed(token)
    }
}
