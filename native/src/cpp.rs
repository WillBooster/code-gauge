use regex::Regex;
use std::ops::Range;
use std::sync::LazyLock;

#[derive(Default)]
pub struct Adjustments {
    pub gaps: Vec<Range<usize>>,
    pub comments: Vec<Range<usize>>,
}

pub fn adjustments(source: &str, cpp: bool) -> Adjustments {
    let mut result = Adjustments::default();
    let mut open: Vec<Guard> = Vec::new();
    let mut condition = Condition::default();
    let mut tokens = Tokens { source, offset: 0 };
    let mut line_start = true;
    let mut after_if = false;
    let mut specifier = None;
    while let Some((start, token)) = tokens.next() {
        if token == "#" && line_start {
            let (name, end) = directive(&mut tokens, &mut result.comments);
            let header = &source[start..end];
            let preserve_condition =
                !cpp && (header.contains("&&") || header.contains("||") || header.contains('?'));
            record_guard(
                &mut open,
                &mut result.gaps,
                name,
                start..end,
                condition.depth > 0 && !preserve_condition,
                cpp,
            );
            line_start = true;
            after_if = false;
            specifier = None;
        } else if token == "\n" {
            line_start = true;
        } else if !is_trivia(token) {
            line_start = false;
            if let Some(group) = open.last_mut() {
                group.observe(token);
            }
            if let Some(range) = specifier.take().filter(|_| token == "(") {
                result.gaps.push(range);
            }
            if cpp && after_if && is_macro_name(token) {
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

#[derive(Default)]
struct Guard {
    headers: Vec<Range<usize>>,
    condition: bool,
    first_token: bool,
    braces: usize,
    external_close: bool,
    else_seam: bool,
    closes_outer_block: bool,
    boolean_continuation: bool,
}

impl Guard {
    fn observe(&mut self, token: &str) {
        if self.first_token && self.condition && matches!(token, "&&" | "||" | "and" | "or") {
            self.boolean_continuation = true;
        }
        self.first_token = false;
        self.else_seam |= self.external_close && token == "else";
        self.external_close = token == "}" && self.braces == 0;
        self.closes_outer_block |= self.external_close;
        match token {
            "{" => self.braces += 1,
            "}" => self.braces = self.braces.saturating_sub(1),
            _ => {}
        }
    }
}

fn record_guard(
    open: &mut Vec<Guard>,
    gaps: &mut Vec<Range<usize>>,
    name: &str,
    header: Range<usize>,
    in_condition: bool,
    cpp: bool,
) {
    match name {
        "if" | "ifdef" | "ifndef" => open.push(Guard {
            headers: vec![header],
            condition: in_condition,
            first_token: true,
            ..Guard::default()
        }),
        "else" | "elif" | "elifdef" | "elifndef" => {
            if let Some(group) = open.last_mut() {
                group.headers.push(header);
                group.first_token = true;
                group.braces = 0;
                group.external_close = false;
            }
        }
        "endif" => {
            let Some(mut group) = open.pop() else {
                return;
            };
            group.headers.push(header);
            let optional = group.headers.len() == 2;
            let split_block = cpp && optional && (group.braces > 0 || group.closes_outer_block);
            if cpp && group.else_seam
                || (cpp || optional) && group.boolean_continuation
                || split_block
            {
                gaps.extend(group.headers);
                if let Some(parent) = open.last_mut() {
                    parent.else_seam |= group.else_seam || split_block;
                    parent.boolean_continuation |= parent.condition && group.boolean_continuation;
                }
            }
        }
        _ => {}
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
