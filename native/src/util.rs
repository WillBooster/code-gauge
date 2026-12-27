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
        self.token_offset(logical, false)
    }

    fn token_offset(&self, logical: usize, before_splices: bool) -> usize {
        let count = self.offsets.partition_point(|splice| {
            splice.joined_offset < logical || !before_splices && splice.joined_offset == logical
        });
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
    csharp_headers: std::cell::OnceCell<Vec<(std::ops::Range<usize>, String, String)>>,
    pub csharp_arms: Option<std::cell::OnceCell<crate::csharp_arms::PhysicalArms>>,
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
            csharp_headers: Default::default(),
            csharp_arms: None,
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

    pub fn directives(&self, csharp: bool) -> Vec<(std::ops::Range<usize>, String, String)> {
        if csharp {
            return self.csharp_headers().to_vec();
        }
        let text = self.spliced.as_ref().map_or(self.code, |s| &s.joined);
        let mut headers = crate::cpp::Tokens::directives(text);
        if let Some(s) = &self.spliced {
            for (range, _, _) in &mut headers {
                *range = s.physical_offset(range.start)..s.physical_offset(range.end);
            }
        }
        headers
    }

    fn csharp_headers(&self) -> &[(std::ops::Range<usize>, String, String)] {
        self.csharp_headers
            .get_or_init(|| crate::csharp::directives(self.code))
    }

    pub fn directive_token_lines(
        &self,
        span: &std::ops::Range<usize>,
        starts: &[usize],
        skip: usize,
    ) -> Vec<usize> {
        if !self.code[span.clone()]
            .trim_end_matches(['\r', '\n'])
            .contains('\n')
        {
            return Vec::new();
        }
        let (text, at, end) = self
            .spliced
            .as_ref()
            .map_or((self.code, span.start, span.end), |s| {
                (s.joined.as_str(), s.offset(span.start), s.offset(span.end))
            });
        crate::cpp::Tokens::new(&text[at..end])
            .filter(|(_, t)| !t.trim().is_empty() && !t.starts_with("//") && !t.starts_with("/*"))
            .skip(skip)
            .map(|(offset, token)| {
                // A closing delimiter can start with a spliced newline. Its first physical byte
                // locates a function-like macro's replacement list in Clang.
                let real = self
                    .spliced
                    .as_ref()
                    .map_or(at + offset, |s| s.token_offset(at + offset, token == ")"));
                starts.partition_point(|p| *p <= real)
            })
            .collect()
    }

    pub fn visit_inactive_syntax(
        &self,
        inactive: Node<'_>,
        mut visit: impl FnMut(Node<'_>, &std::ops::Range<usize>) -> bool,
    ) {
        if let Some(plan) = &self.csharp_arms {
            plan.get_or_init(|| crate::csharp_arms::PhysicalArms::new(self))
                .visit_syntax(self, inactive, &mut visit);
        }
    }

    pub fn csharp_groups(&self, root: Node<'_>) -> Vec<Vec<std::ops::Range<usize>>> {
        let mut open = Vec::new();
        let mut groups = Vec::new();
        for (word, span, parent) in self.csharp_directives(root) {
            if word == "if" {
                open.push((parent, vec![span]));
            } else if let Some((_, group)) = open.last_mut() {
                group.push(span);
                if word == "endif" {
                    let (first, group) = open.pop().unwrap();
                    if group.len() >= 2
                        && compatible_csharp_context(first, parent, self, group.last().unwrap().end)
                    {
                        groups.push(group);
                    }
                }
            }
        }
        groups.sort_unstable_by_key(|group| group[0].start);
        groups
    }

    fn csharp_directives<'t>(
        &self,
        root: Node<'t>,
    ) -> Vec<(&str, std::ops::Range<usize>, Node<'t>)> {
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
            let headers = self.csharp_headers();
            let first = headers.partition_point(|(span, _, _)| span.start < start);
            for (span, word, _) in headers[first..]
                .iter()
                .take_while(|(span, _, _)| span.start < end)
            {
                if matches!(word.as_str(), "if" | "elif" | "else" | "endif") {
                    directives.push((
                        word.as_str(),
                        span.clone(),
                        node.parent_node().unwrap_or(root),
                    ));
                }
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
            let text = self.spliced.as_ref().map_or(self.code, |text| &text.joined);
            let adjustments = crate::cpp::adjustments(text);
            let physical = |range: std::ops::Range<usize>| match &self.spliced {
                Some(text) => text.physical_offset(range.start)..text.physical_offset(range.end),
                None => range,
            };
            gaps.extend(adjustments.gaps.into_iter().map(physical));
            self.header_comments = adjustments.comments.into_iter().map(physical).collect();
        }
        if gaps.is_empty() {
            return Vec::new();
        }
        included_ranges(self.code, gaps)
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
            if kind == "raw_string_literal" {
                ranges.extend(text.find('"').map(|quote| start + quote..end));
            } else {
                // The grammar leaves macro replacements opaque, including any raw literals.
                let literals = crate::cpp::raw_string_literals(text);
                ranges.extend(literals.map(|range| start + range.start..start + range.end));
            }
        });
        ranges
    }

    pub fn utf8_offset(&self, node_byte: usize) -> usize {
        match &self.utf8_offset_by_unit {
            None => node_byte / 2,
            Some(map) => map[node_byte / 2] as usize,
        }
    }
}

fn compatible_csharp_context(
    first: Node<'_>,
    last: Node<'_>,
    source: &Source<'_>,
    group_end: usize,
) -> bool {
    // A conditional value cannot supply two expressions. A directive inside a method
    // signature whose body follows it also cannot separate complete sibling declarations.
    first.kind_name() != "arrow_expression_clause"
        && !(last.kind_name() == "method_declaration"
            && first != last
            && last
                .child_by_field_name("body")
                .is_some_and(|body| source.utf8_offset(body.start_byte()) >= group_end)
            && first.kind_name() == "declaration_list")
}

pub fn csharp_conditional(line: &str) -> Option<&str> {
    let tail = line
        .trim_start_matches('\u{feff}')
        .trim_start()
        .strip_prefix('#')?
        .trim_start();
    let (_, name) = crate::cpp::Tokens::new(tail).next()?;
    matches!(name, "if" | "elif" | "else" | "endif").then_some(name)
}

fn utf8_offsets(code: &str) -> Vec<u32> {
    let mut offsets = Vec::with_capacity(code.len() + 1);
    for (offset, character) in code.char_indices() {
        offsets.extend(std::iter::repeat_n(offset as u32, character.len_utf16()));
    }
    offsets.push(code.len() as u32);
    offsets
}

pub fn included_ranges(
    code: &str,
    mut gaps: Vec<std::ops::Range<usize>>,
) -> Vec<tree_sitter::Range> {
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
    source_text(node.start_byte(), node.end_byte(), code)
}

pub fn source_text<'a>(start: usize, end: usize, code: &'a Source<'_>) -> &'a str {
    let start = code.utf8_offset(start);
    let end = code.utf8_offset(end);
    let text = &code.code[start..end];
    if let Some(spliced) = &code.spliced {
        if text.contains('\\') {
            return &spliced.joined[spliced.offset(start)..spliced.offset(end)];
        }
    }
    text
}

pub fn is_verbatim_identifier(node: Node<'_>, code: &Source<'_>) -> bool {
    node.kind_name() == "identifier"
        && match crate::tree_index::language_name() {
            "kotlin" => matches!(node_text(node, code), "true" | "false" | "null"),
            "go" => is_go_constant(node, code) || is_non_operand_identifier(node, code),
            "csharp" => is_non_operand_identifier(node, code),
            _ => false,
        }
}

fn is_go_constant(node: Node<'_>, code: &Source<'_>) -> bool {
    let name = node_text(node, code);
    match name {
        "iota" => std::iter::successors(node.parent_node(), |parent| parent.parent_node()).any(
            |ancestor| {
                ancestor.kind_name() == "const_spec"
                    && ancestor.child_by_field_name("name") != Some(node)
            },
        ),
        "nil" | "true" | "false" => {
            let mut parent = node.parent_node();
            while let Some(scope) = parent {
                if matches!(
                    scope.kind_name(),
                    "parameter_declaration" | "variadic_parameter_declaration"
                ) {
                    return false;
                }
                if matches!(
                    scope.kind_name(),
                    "function_declaration" | "method_declaration" | "func_literal"
                ) && scope
                    .child_by_field_name("parameters")
                    .is_some_and(|parameters| {
                        named_children(parameters).into_iter().any(|param| {
                            find_children_by_field_name(param, "name")
                                .iter()
                                .any(|&binding| node_text(binding, code) == name)
                        })
                    })
                {
                    return false;
                }
                parent = scope.parent_node();
            }
            true
        }
        _ => false,
    }
}

pub fn is_non_operand_identifier(node: Node<'_>, code: &Source<'_>) -> bool {
    node.kind_name() == "identifier"
        && node
            .parent_node()
            .is_some_and(|parent| match parent.kind_name() {
                "accessor_declaration" | "attribute_target_specifier" => true,
                "selector_expression" => is_go_type_position(parent, code),
                _ => false,
            })
}

pub fn is_go_type_position(mut node: Node<'_>, code: &Source<'_>) -> bool {
    if crate::tree_index::language_name() != "go" {
        return false;
    }
    let mut indexed = false;
    let mut receiver = false;
    while let Some(parent) = node.parent_node() {
        match parent.kind_name() {
            "index_expression" => {
                receiver |= node.kind_name() == "selector_expression"
                    && parent.child_by_field_name("operand") == Some(node);
                indexed = true;
            }
            "parenthesized_expression" => {}
            "call_expression" => {
                return indexed && !receiver && parent.child_by_field_name("function") == Some(node)
            }
            "composite_literal" => return parent.child_by_field_name("type") == Some(node),
            "argument_list" => {
                return parent
                    .parent_node()
                    .and_then(|call| call.child_by_field_name("function"))
                    .is_some_and(|callee| matches!(node_text(callee, code), "make" | "new"))
                    && std::iter::successors(node.prev_named_sibling(), Node::prev_named_sibling)
                        .all(|sibling| sibling.kind_name() == "comment");
            }
            _ => return false,
        }
        node = parent;
    }
    false
}

/// A contextual keyword used as a name can wrap the keyword token in C# and JavaScript.
pub fn is_token(node: Node<'_>) -> bool {
    node.child_count() == 0
        || (node.kind_name() == "dimensions"
            && node.named_child_count() == 0
            && node
                .parent_node()
                .and_then(|array| array.parent_node())
                .is_some_and(|owner| owner.kind_name() == "class_literal"))
        || matches!(
            node.kind_name(),
            "identifier"
                | "implicit_parameter"
                | "property_identifier"
                | "shorthand_property_identifier"
                | "shorthand_property_identifier_pattern"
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

const RUST_PRIMITIVE_TYPES: &[&str] = &[
    "u8", "i8", "u16", "i16", "u32", "i32", "u64", "i64", "u128", "i128", "usize", "isize", "f32",
    "f64", "bool", "char", "str",
];

/// The Rust grammar spells built-in types among macro tokens as plain identifiers
/// (`reader!(ReadU16, u16)`).
pub(crate) fn is_rust_primitive_type_token(
    node: Node<'_>,
    parent: Node<'_>,
    code: &Source<'_>,
) -> bool {
    matches!(
        parent.kind_name(),
        "token_tree" | "token_repetition" | "token_tree_pattern" | "token_repetition_pattern"
    ) && node.kind_name() == "identifier"
        && crate::tree_index::language_name() == "rust"
        && RUST_PRIMITIVE_TYPES.contains(&node_text(node, code))
}
