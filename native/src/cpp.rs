use regex::Regex;
use std::ops::Range;
use std::sync::LazyLock;

#[derive(Default)]
pub struct Adjustments {
    pub gaps: Vec<Range<usize>>,
    pub comments: Vec<Range<usize>>,
}

pub fn adjustments(source: &str) -> Adjustments {
    let mut result = Adjustments::default();
    let mut open = Vec::new();
    let mut condition = Condition::default();
    let mut tokens = Tokens { source, offset: 0 };
    let mut line_start = true;
    let mut after_if = false;
    let mut specifier = None;
    while let Some((start, token)) = tokens.next() {
        if token == "#" && line_start {
            let (name, end) = directive(&mut tokens, &mut result.comments);
            record_guard(
                source,
                &mut open,
                &mut result.gaps,
                name,
                start..end,
                condition.depth > 0,
            );
            line_start = true;
            after_if = false;
            specifier = None;
        } else if token == "\n" {
            line_start = true;
        } else if !is_trivia(token) {
            line_start = false;
            if let Some(range) = specifier.take().filter(|_| token == "(") {
                result.gaps.push(range);
            }
            if after_if && is_macro_name(token) {
                specifier = Some(start..start + token.len());
            }
            condition.observe(token, after_if);
            after_if = token == "if";
        }
    }
    result
}

#[derive(Default)]
struct Condition {
    depth: usize,
    before_open: bool,
}

impl Condition {
    fn observe(&mut self, token: &str, after_if: bool) {
        match token {
            "(" if self.depth > 0 || self.before_open => self.depth += 1,
            ")" => self.depth = self.depth.saturating_sub(1),
            _ => {}
        }
        self.before_open = matches!(token, "if" | "while" | "for" | "switch")
            || after_if && (token == "constexpr" || is_macro_name(token));
    }
}

fn is_macro_name(token: &str) -> bool {
    !matches!(token, "constexpr" | "consteval")
        && token.starts_with(|c: char| c == '_' || c.is_alphabetic())
        && token.chars().all(|c| c == '_' || c.is_alphanumeric())
}

fn directive<'a>(tokens: &mut Tokens<'a>, comments: &mut Vec<Range<usize>>) -> (&'a str, usize) {
    let mut name = "";
    for (start, token) in tokens.by_ref() {
        if token == "\n" {
            break;
        }
        if is_comment(token) {
            comments.push(start..start + token.len());
        } else if name.is_empty() && !is_trivia(token) {
            name = token;
        }
    }
    (name, tokens.offset)
}

struct Guard {
    headers: Vec<Range<usize>>,
    condition: bool,
    nested_continuation: bool,
}

fn record_guard(
    source: &str,
    open: &mut Vec<Guard>,
    gaps: &mut Vec<Range<usize>>,
    name: &str,
    header: Range<usize>,
    in_condition: bool,
) {
    match name {
        "if" | "ifdef" | "ifndef" => open.push(Guard {
            headers: vec![header],
            condition: in_condition,
            nested_continuation: false,
        }),
        "else" | "elif" | "elifdef" | "elifndef" => {
            if let Some(group) = open.last_mut() {
                group.headers.push(header);
            }
        }
        "endif" => {
            let Some(mut group) = open.pop() else {
                return;
            };
            group.headers.push(header);
            if group.nested_continuation
                || group.headers.windows(2).any(|arm| {
                    starts_continuation(&source[arm[0].end..arm[1].start], group.condition)
                })
            {
                gaps.extend(group.headers);
                if let Some(parent) = open.last_mut() {
                    parent.nested_continuation |= parent.condition && group.condition;
                }
            }
        }
        _ => {}
    }
}

fn starts_continuation(source: &str, condition: bool) -> bool {
    let tokens = Tokens { source, offset: 0 };
    let mut code = tokens
        .map(|(_, token)| token)
        .filter(|token| !is_trivia(token));
    match code.next() {
        Some("}") => code.next() == Some("else"),
        Some("&&" | "||" | "and" | "or") => condition,
        _ => false,
    }
}

fn is_comment(token: &str) -> bool {
    token.starts_with("//") || token.starts_with("/*")
}

fn is_trivia(token: &str) -> bool {
    token.as_bytes()[0].is_ascii_whitespace() || is_comment(token)
}

struct Tokens<'a> {
    source: &'a str,
    offset: usize,
}

impl<'a> Iterator for Tokens<'a> {
    type Item = (usize, &'a str);

    fn next(&mut self) -> Option<Self::Item> {
        static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
            r#"(?xs)\A(?: //[^\n]* | /\* .*? (?: \*/ | \z ) | "(?: \\. | [^"\\\n] )* "? | '(?: \\. | [^'\\\n] )* '? | && | \|\| | [0-9][\w'.]* | [\w]+ | [\x20\t\r\x0B\x0C]+ | . )"#
        ).unwrap()
        });
        let text = self.source.get(self.offset..)?;
        if text.is_empty() {
            return None;
        }
        let len = raw_length(text).unwrap_or_else(|| TOKEN.find(text).unwrap().end());
        let start = self.offset;
        self.offset += len;
        Some((start, &text[..len]))
    }
}

fn raw_length(text: &str) -> Option<usize> {
    let prefix = ["R\"", "u8R\"", "uR\"", "UR\"", "LR\""]
        .into_iter()
        .find(|prefix| text.starts_with(prefix))?;
    let tail = &text[prefix.len()..];
    let open = tail.bytes().take(17).position(|b| b == b'(')?;
    let delimiter = &tail[..open];
    if delimiter
        .bytes()
        .any(|b| b.is_ascii_whitespace() || matches!(b, b')' | b'\\'))
    {
        return None;
    }
    let close = format!("){delimiter}\"");
    let start = prefix.len() + open + 1;
    Some(
        text[start..]
            .find(&close)
            .map_or(text.len(), |i| start + i + close.len()),
    )
}
