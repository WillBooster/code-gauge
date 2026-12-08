use regex::Regex;
use std::ops::Range;
use std::sync::LazyLock;

#[derive(Default)]
pub struct Adjustments {
    pub gaps: Vec<Range<usize>>,
    pub comments: Vec<Range<usize>>,
}

// code-gauge-allow functionCognitiveComplexity -- logical tokens update guard, condition, and macro state in source order
// code-gauge-allow functionNcss -- logical tokens update guard, condition, and macro state in source order
pub fn adjustments(source: &str) -> Adjustments {
    let mut result = Adjustments::default();
    let mut open: Vec<Guard> = Vec::new();
    let mut condition = Condition::default();
    let mut tokens = Tokens::file(source);
    let mut line_start = true;
    let mut after_if = false;
    let mut specifier = None;
    while let Some((start, token)) = tokens.next() {
        if matches!(token, "#" | "%:") && line_start {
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
        } else if is_comment(token) {
            result.comments.push(start..start + token.len());
            line_start |= token.contains('\n');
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
            let split_block = optional && (group.braces > 0 || group.closes_outer_block);
            if group.else_seam || group.boolean_continuation || split_block {
                if group.else_seam {
                    omit_repeated_arm_boundaries(source, &group.headers, gaps);
                }
                gaps.extend(group.headers.iter().cloned());
                if let Some(parent) = open.last_mut() {
                    parent.else_seam |= group.else_seam;
                    parent.boolean_continuation |= parent.condition && group.boolean_continuation;
                }
            }
        }
        _ => {}
    }
}

pub(crate) fn omit_repeated_arm_boundaries(
    source: &str,
    headers: &[Range<usize>],
    gaps: &mut Vec<Range<usize>>,
) {
    if headers.len() < 3 {
        return;
    }
    let arms: Vec<_> = headers
        .windows(2)
        .map(|pair| {
            let range = pair[0].end..pair[1].start;
            (range.start, arm_boundary(&source[range]))
        })
        .collect();
    let Some((_, first)) = arms.first() else {
        return;
    };
    if first.closes == 0
        || arms
            .iter()
            .any(|(_, arm)| arm.closes != first.closes || arm.opens != 0)
    {
        return;
    }
    for (offset, arm) in arms.into_iter().skip(1) {
        gaps.extend(
            arm.gaps
                .into_iter()
                .map(|gap| offset + gap.start..offset + gap.end),
        );
    }
}

#[derive(Default)]
struct ArmBoundary {
    closes: usize,
    opens: usize,
    gaps: Vec<Range<usize>>,
}

fn arm_boundary(arm: &str) -> ArmBoundary {
    let mut result = ArmBoundary::default();
    let mut outer_close = false;
    for (start, token) in Tokens::new(arm).filter(|(_, t)| !is_trivia(t)) {
        let unmatched = token == "}" && result.opens == 0;
        if unmatched || (outer_close && token == "else") {
            result.gaps.push(start..start + token.len());
        }
        outer_close = unmatched;
        match token {
            "{" => result.opens += 1,
            "}" if unmatched => result.closes += 1,
            "}" => result.opens -= 1,
            _ => {}
        }
    }
    result
}

fn is_comment(token: &str) -> bool {
    token.starts_with("//") || token.starts_with("/*")
}

fn is_trivia(token: &str) -> bool {
    token.as_bytes()[0].is_ascii_whitespace() || is_comment(token)
}

pub(crate) struct Tokens<'a> {
    source: &'a str,
    offset: usize,
}

impl<'a> Tokens<'a> {
    pub fn new(source: &'a str) -> Self {
        Self { source, offset: 0 }
    }

    fn file(source: &'a str) -> Self {
        Self {
            source,
            offset: source.len() - source.trim_start_matches('\u{feff}').len(),
        }
    }

    pub fn directives(code: &str, csharp: bool) -> Vec<(Range<usize>, String, String)> {
        let mut result = Vec::new();
        let mut tokens = Tokens::file(code);
        let mut line_start = true;
        while let Some((start, token)) = tokens.next() {
            if csharp && tokens.skip_csharp_string(start) {
                line_start = false;
                continue;
            }
            if line_start && (token == "#" || !csharp && token == "%:") {
                result.push(tokens.header(start));
                line_start = true;
            } else if token.contains('\n') && is_trivia(token) {
                line_start = true;
            } else if !is_trivia(token) {
                line_start = false;
            }
        }
        result
    }
    fn skip_csharp_string(&mut self, start: usize) -> bool {
        if let Some(end) = csharp_string_end(self.source, start) {
            self.offset = end;
            true
        } else {
            false
        }
    }

    fn header(&mut self, start: usize) -> (Range<usize>, String, String) {
        let mut parts = String::new();
        for (_, part) in self.by_ref() {
            if part == "\n" {
                break;
            }
            parts.push_str(if is_comment(part) { " " } else { part });
        }
        let parts = parts.trim_start();
        let end = parts
            .find(|c: char| !c.is_alphanumeric() && c != '_')
            .unwrap_or(parts.len());
        (
            start..self.offset,
            parts[..end].to_owned(),
            parts[end..].trim().to_owned(),
        )
    }
}

fn csharp_string_end(code: &str, start: usize) -> Option<usize> {
    let tail = &code[start..];
    if let Some(mut rest) = tail.strip_prefix("@\"") {
        while let Some(quote) = rest.find('"') {
            rest = &rest[quote + 1..];
            if let Some(after) = rest.strip_prefix('"') {
                rest = after;
            } else {
                return Some(code.len() - rest.len());
            }
        }
        return Some(code.len());
    }
    let quotes = tail.bytes().take_while(|c| *c == b'"').count();
    if quotes < 3 {
        return None;
    }
    let delimiter = &tail[..quotes];
    Some(
        tail[quotes..]
            .find(delimiter)
            .map_or(code.len(), |end| start + 2 * quotes + end),
    )
}

impl<'a> Iterator for Tokens<'a> {
    type Item = (usize, &'a str);

    fn next(&mut self) -> Option<Self::Item> {
        static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
            r#"(?xs)\A(?: //[^\n]* | /\* .*? (?: \*/ | \z ) | "(?: \\. | [^"\\\n] )* "? | (?:u8|u|U|L)? '(?: \\. | [^'\\\n] )* '? | && | \|\| | == | != | >= | <= | << | >> | %:%: | %: | \#\# | [0-9][\w'.]* | [\w]+ | [\x20\t\r\x0B\x0C]+ | . )"#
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
