use tree_sitter::Node;

use crate::tree_index::{with_indexed_children, NodeExt};

struct SplicedCText {
    joined: String,
    offsets: Vec<Splice>,
}

struct Splice {
    start: usize,
    end: usize,
    joined_offset: usize,
}

impl SplicedCText {
    fn new(source: &Source<'_>, language: &str, root: Node<'_>) -> Option<Self> {
        if !matches!(language, "c" | "cpp") {
            return None;
        }
        static LINE_SPLICE: std::sync::LazyLock<regex::Regex> =
            std::sync::LazyLock::new(|| regex::Regex::new(r"\\(?:\r\n?|\n\r?)").unwrap());
        let code = source.code;
        let mut matches = LINE_SPLICE.find_iter(code).peekable();
        matches.peek()?;
        let mut protected = source.raw_string_ranges(root).into_iter().peekable();
        let mut joined = String::with_capacity(code.len());
        let mut offsets = Vec::new();
        let mut previous_end = 0;
        for splice in matches {
            while protected
                .next_if(|range| range.end <= splice.start())
                .is_some()
            {}
            if protected
                .peek()
                .is_some_and(|range| range.contains(&splice.start()))
            {
                continue;
            }
            joined.push_str(&code[previous_end..splice.start()]);
            previous_end = splice.end();
            offsets.push(Splice {
                start: splice.start(),
                end: previous_end,
                joined_offset: joined.len(),
            });
        }
        joined.push_str(&code[previous_end..]);
        Some(Self { joined, offsets })
    }

    fn offset(&self, physical: usize) -> usize {
        let count = self
            .offsets
            .partition_point(|splice| splice.start <= physical);
        self.offsets[..count].last().map_or(physical, |splice| {
            splice.joined_offset + physical.saturating_sub(splice.end)
        })
    }

    fn physical_offset(&self, logical: usize) -> usize {
        let count = self
            .offsets
            .partition_point(|splice| splice.joined_offset <= logical);
        self.offsets[..count].last().map_or(logical, |splice| {
            splice.end + (logical - splice.joined_offset)
        })
    }
}

/// The measured source. Trees are parsed from UTF-16 (matching node-tree-sitter, which parses
/// JavaScript strings as UTF-16 — tree-sitter's error recovery can differ between encodings), so
/// node "byte" offsets and columns are UTF-16 code units x 2; this maps them back to UTF-8 slices
/// of the original string without allocating per node.
pub struct Source<'a> {
    pub header_comments: Vec<std::ops::Range<usize>>,
    pub code: &'a str,
    spliced: Option<SplicedCText>,
    /// UTF-16 unit -> UTF-8 byte offset. None for pure-ASCII sources, where the two coincide, so
    /// the table's 4-bytes-per-unit cost is only paid for sources that actually need mapping.
    utf8_offset_by_unit: Option<Vec<u32>>,
}

impl<'a> Source<'a> {
    pub fn plain(code: &'a str) -> Self {
        Self {
            code,
            header_comments: Vec::new(),
            utf8_offset_by_unit: (!code.is_ascii()).then(|| utf8_offsets(code)),
            spliced: None,
        }
    }

    pub fn new(code: &'a str, language: &str, root: Node<'_>) -> Self {
        let mut source = Self::plain(code);
        source.spliced = SplicedCText::new(&source, language, root);
        source
    }

    pub fn csharp_branch_ranges(&self, root: Node<'_>) -> Vec<tree_sitter::Range> {
        let directives = self.csharp_directives(root);
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&crate::languages::find_language("csharp").unwrap().grammar())
            .unwrap();
        let mut groups: Vec<Vec<std::ops::Range<usize>>> = Vec::new();
        let mut gaps = Vec::new();
        for (word, span) in directives {
            if word == "if" {
                groups.push(vec![span]);
            } else if let Some(group) = groups.last_mut() {
                group.push(span);
                if word == "endif" {
                    let group = groups.pop().unwrap();
                    if group.len() > 2 && complete_csharp_arms(self.code, &group, &mut parser) {
                        gaps.extend(group);
                    }
                }
            }
        }
        if gaps.is_empty() {
            Vec::new()
        } else {
            included_ranges(self.code, gaps)
        }
    }

    fn csharp_directives(&self, root: Node<'_>) -> Vec<(&str, std::ops::Range<usize>)> {
        let mut directives = Vec::new();
        crate::tree_index::visit_named_nodes(root, |node| {
            if !matches!(
                node.kind_name(),
                "preproc_if" | "preproc_endif" | "preproc_inactive"
            ) {
                return;
            }
            let start = self.utf8_offset(node.start_byte());
            let end = self.utf8_offset(node.end_byte());
            let mut offset = start;
            for line in self.code[start..end].split_inclusive('\n') {
                let next = offset + line.len();
                if let Some(word) = csharp_conditional(line) {
                    directives.push((word, offset..next));
                }
                offset = next;
            }
        });
        directives
    }

    pub fn parsing_ranges(&mut self, language: &str, root: Node<'_>) -> Vec<tree_sitter::Range> {
        let mut gaps = Vec::new();
        if let Some(text) = &self.spliced {
            gaps.extend(text.offsets.iter().map(|s| s.start..s.end));
        }
        if language == "cpp" && root.has_error() {
            let mut comments = Vec::new();
            crate::tree_index::visit_named_nodes(root, |node| {
                if let Some(specifier) = self.cpp_if_macro(node) {
                    gaps.push(specifier);
                }
                if let Some(guards) = self.split_else_guards(node, &mut comments) {
                    gaps.extend(guards);
                }
            });
            comments.sort_unstable_by_key(|span| span.start);
            comments.dedup();
            self.header_comments = comments;
        }
        if gaps.is_empty() {
            return Vec::new();
        }
        included_ranges(self.code, gaps)
    }

    fn cpp_if_macro(&self, node: Node<'_>) -> Option<std::ops::Range<usize>> {
        if !node.is_error() || node_text(node, self) != "if" {
            return None;
        }
        let statement = node.next_named_sibling()?;
        let call = statement.named_child(0)?;
        let name = call.child_by_field_name("function")?;
        (statement.kind_name() == "expression_statement" && name.kind_name() == "identifier")
            .then(|| self.utf8_offset(name.start_byte())..self.utf8_offset(name.end_byte()))
    }

    fn split_else_guards(
        &self,
        node: Node<'_>,
        comments: &mut Vec<std::ops::Range<usize>>,
    ) -> Option<Vec<std::ops::Range<usize>>> {
        if !node.has_error() || !matches!(node.kind_name(), "preproc_if" | "preproc_ifdef") {
            return None;
        }
        let endif = node.child(node.child_count().checked_sub(1)?)?;
        if endif.kind_name() != "#endif" || endif.is_missing() {
            return None;
        }
        let close = self.utf8_offset(endif.start_byte())..self.utf8_offset(endif.end_byte());
        let mut guards = Vec::new();
        let mut arm = Some(node);
        while let Some(branch) = arm {
            arm = branch.child_by_field_name("alternative");
            let start = self.utf8_offset(branch.start_byte());
            let end = arm.map_or(close.start, |next| self.utf8_offset(next.start_byte()));
            guards.push(self.seam_header(start, end, comments)?);
        }
        guards.push(close);
        Some(guards)
    }

    fn seam_header(
        &self,
        start: usize,
        end: usize,
        comments: &mut Vec<std::ops::Range<usize>>,
    ) -> Option<std::ops::Range<usize>> {
        let header = self.logical_text(start, end);
        let physical = |offset| {
            self.spliced.as_ref().map_or(start + offset, |text| {
                text.physical_offset(text.offset(start) + offset)
            })
        };
        let length = cpp_directive_end(header, |from, to| {
            comments.push(physical(from)..physical(to))
        })?;
        let body_start = physical(length);
        let body = &header[length..];
        let tail =
            skip_cpp_trivia(skip_cpp_trivia(body)?.strip_prefix('}')?)?.strip_prefix("else")?;
        if tail.starts_with(|c: char| c.is_alphanumeric() || c == '_') {
            return None;
        }
        Some(start..body_start)
    }

    fn logical_text(&self, start: usize, end: usize) -> &str {
        if let Some(spliced) = &self.spliced {
            &spliced.joined[spliced.offset(start)..spliced.offset(end)]
        } else {
            &self.code[start..end]
        }
    }

    fn raw_string_ranges(&self, root: Node<'_>) -> Vec<std::ops::Range<usize>> {
        let mut ranges = Vec::new();
        if !self.code.contains('R') || !self.code.contains('"') {
            return ranges;
        }
        crate::tree_index::visit_named_nodes(root, |node| {
            let kind = node.kind_name();
            if !matches!(kind, "raw_string_literal" | "preproc_arg") {
                return;
            }
            let start = self.utf8_offset(node.start_byte());
            let end = self.utf8_offset(node.end_byte());
            let text = &self.code[start..end];
            if let Some(quote) = text.find('"') {
                if kind == "raw_string_literal" {
                    ranges.push(start + quote..end);
                } else if text.contains('R') {
                    // The grammar leaves macro replacements opaque, including any raw literals.
                    ranges.push(start..end);
                }
            }
        });
        ranges
    }

    fn utf8_offset(&self, node_byte: usize) -> usize {
        match &self.utf8_offset_by_unit {
            None => node_byte / 2,
            Some(map) => map[node_byte / 2] as usize,
        }
    }
}

pub fn csharp_conditional(line: &str) -> Option<&str> {
    let name = line
        .trim_start()
        .strip_prefix('#')?
        .trim_start()
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .next()?;
    matches!(name, "if" | "elif" | "else" | "endif").then_some(name)
}

fn complete_csharp_arms(
    code: &str,
    group: &[std::ops::Range<usize>],
    parser: &mut tree_sitter::Parser,
) -> bool {
    // Alternative headers can concatenate into a valid nested statement. Each arm must be
    // complete in the same context before removing its conditional directives.
    [
        ("", ""),
        ("class C {\n", "\n}"),
        ("class C { void M() {\n", "\n} }"),
    ]
    .iter()
    .any(|(before, after)| {
        group.windows(2).all(|pair| {
            let body = &code[pair[0].end..pair[1].start];
            let fragment = format!("{before}{body}{after}");
            parser
                .parse(fragment.as_bytes())
                .is_some_and(|tree| !tree.root_node().has_error())
        })
    })
}

fn utf8_offsets(code: &str) -> Vec<u32> {
    let mut offsets = Vec::with_capacity(code.len() + 1);
    for (offset, character) in code.char_indices() {
        offsets.extend(std::iter::repeat_n(offset as u32, character.len_utf16()));
    }
    offsets.push(code.len() as u32);
    offsets
}

fn cpp_directive_end(header: &str, mut comment: impl FnMut(usize, usize)) -> Option<usize> {
    let bytes = header.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                let start = i;
                i += 2;
                i += header[i..].find("*/")? + 2;
                comment(start, i);
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                let start = i;
                i += header[i..].find('\n')?;
                comment(start, i);
            }
            b'\n' => return Some(i + 1),
            quote @ (b'"' | b'\'') => {
                i += 1;
                while i < bytes.len() && bytes[i] != quote {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

fn skip_cpp_trivia(mut text: &str) -> Option<&str> {
    loop {
        text = text.trim_start();
        if let Some(comment) = text.strip_prefix("//") {
            text = comment.split_once('\n')?.1;
        } else if let Some(comment) = text.strip_prefix("/*") {
            text = comment.split_once("*/")?.1;
        } else {
            return Some(text);
        }
    }
}

fn included_ranges(code: &str, mut gaps: Vec<std::ops::Range<usize>>) -> Vec<tree_sitter::Range> {
    gaps.sort_unstable_by_key(|gap| gap.start);
    let mut ranges = Vec::new();
    let mut end = 0;
    let mut offset = 0;
    let mut point = tree_sitter::Point::new(0, 0);
    for gap in gaps
        .into_iter()
        .chain(std::iter::once(code.len()..code.len()))
    {
        let start_byte = offset;
        let start_point = point;
        if gap.start > end {
            advance_position(&code[end..gap.start], &mut offset, &mut point);
            ranges.push(tree_sitter::Range {
                start_byte,
                start_point,
                end_byte: offset,
                end_point: point,
            });
            end = gap.start;
        }
        if gap.end > end {
            advance_position(&code[end..gap.end], &mut offset, &mut point);
            end = gap.end;
        }
    }
    ranges
}

fn advance_position(text: &str, offset: &mut usize, point: &mut tree_sitter::Point) {
    for unit in text.encode_utf16() {
        *offset += 2;
        if unit == 10 {
            point.row += 1;
            point.column = 0;
        } else {
            point.column += 2;
        }
    }
}

pub fn node_text<'a>(node: Node<'_>, code: &'a Source<'_>) -> &'a str {
    let start = code.utf8_offset(node.start_byte());
    let end = code.utf8_offset(node.end_byte());
    let text = &code.code[start..end];
    if let Some(spliced) = &code.spliced {
        if text.contains('\\') {
            return &spliced.joined[spliced.offset(start)..spliced.offset(end)];
        }
    }
    text
}

/// Kotlin spells `true`, `false`, and `null` as plain identifiers, which the other grammars give
/// literal node kinds of their own (an identifier with that text, e.g. Go's `null`, is a variable).
pub fn is_kotlin_keyword_literal(node: Node<'_>, code: &Source<'_>) -> bool {
    crate::tree_index::language_name() == "kotlin"
        && node.kind_name() == "identifier"
        && matches!(node_text(node, code), "true" | "false" | "null")
}

/// A contextual keyword used as a name can wrap the keyword token in C# and JavaScript.
pub fn is_token(node: Node<'_>) -> bool {
    node.child_count() == 0
        || matches!(
            node.kind_name(),
            "identifier" | "implicit_parameter" | "property_identifier"
        )
}

pub fn named_children<'t>(node: Node<'t>) -> Vec<Node<'t>> {
    with_indexed_children(node, |children| {
        children.iter().copied().filter(Node::is_named).collect()
    })
    .unwrap_or_else(|| {
        let mut cursor = node.walk();
        node.named_children(&mut cursor).collect()
    })
}

pub fn all_children<'t>(node: Node<'t>) -> Vec<Node<'t>> {
    with_indexed_children(node, <[_]>::to_vec).unwrap_or_else(|| {
        let mut cursor = node.walk();
        node.children(&mut cursor).collect()
    })
}

/// Returns a cleared buffer to thread-local storage unless an outlier file grew it past `max_capacity`.
pub fn recycle_vec<T>(used: &mut Vec<T>, retained: &mut Vec<T>, max_capacity: usize) {
    let mut buffer = std::mem::take(used);
    buffer.clear();
    if buffer.capacity() <= max_capacity && buffer.capacity() > retained.capacity() {
        *retained = buffer;
    }
}

/// Children carrying the field, with node-tree-sitter's vendored-core semantics: extra children
/// (error-recovery nodes, comments) inherit the field of the preceding structural sibling.
/// The core instead reports no field for extras (ts_node_field_name_for_child returns early for
/// them), which would desynchronize field-based extraction on malformed source.
pub fn find_children_by_field_name<'t>(node: Node<'t>, field_name: &str) -> Vec<Node<'t>> {
    let mut children = Vec::new();
    let mut preceding_structural_field = None;
    for index in 0..node.child_count() {
        if let Some(child) = node.child(index) {
            let field = if child.is_extra() {
                preceding_structural_field
            } else {
                let field = node.field_name_for_child(index);
                preceding_structural_field = field;
                field
            };
            if field == Some(field_name) {
                children.push(child);
            }
        }
    }
    children
}

/// Splits like JavaScript's `code.split(/\r\n|\n|\r/)`, with `[]` for empty input as in classifyLines.
pub fn split_lines(code: &str) -> Vec<&str> {
    if code.is_empty() {
        return Vec::new();
    }
    let bytes = code.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0;
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'\r' => {
                lines.push(&code[start..index]);
                index += if bytes.get(index + 1) == Some(&b'\n') {
                    2
                } else {
                    1
                };
                start = index;
            }
            b'\n' => {
                lines.push(&code[start..index]);
                index += 1;
                start = index;
            }
            _ => index += 1,
        }
    }
    lines.push(&code[start..]);
    lines
}

/// JavaScript's `\s` character class (WhiteSpace + LineTerminator), which `String.prototype.trim`
/// also uses; Rust's `char::is_whitespace` differs (it excludes U+FEFF), so this is spelled out.
pub fn is_js_whitespace(character: char) -> bool {
    matches!(
        character,
        '\t' | '\n' | '\u{000B}' | '\u{000C}' | '\r' | ' ' | '\u{00A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

/// JavaScript ToInt32 for integer-valued numbers (all hash arithmetic stays below 2^53).
pub fn to_int32(value: i64) -> i32 {
    value as i32
}

pub fn is_else_if_clause(node: Node<'_>) -> bool {
    node.kind_name() == "else_clause" && node.child_by_field_name("condition").is_some()
}

/// Kotlin's `try { } catch { }` shares its node kind with Rust's `?` operator; only the Kotlin form
/// starts with the `try` keyword.
pub fn is_kotlin_try_expression(node: Node<'_>) -> bool {
    node.kind_name() == "try_expression"
        && node
            .child(0)
            .is_some_and(|keyword| !keyword.is_named() && keyword.kind_name() == "try")
}
