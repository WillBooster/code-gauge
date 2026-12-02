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
}

/// The measured source. Trees are parsed from UTF-16 (matching node-tree-sitter, which parses
/// JavaScript strings as UTF-16 — tree-sitter's error recovery can differ between encodings), so
/// node "byte" offsets and columns are UTF-16 code units x 2; this maps them back to UTF-8 slices
/// of the original string without allocating per node.
pub struct Source<'a> {
    pub code: &'a str,
    spliced: Option<SplicedCText>,
    /// UTF-16 unit -> UTF-8 byte offset. None for pure-ASCII sources, where the two coincide, so
    /// the table's 4-bytes-per-unit cost is only paid for sources that actually need mapping.
    utf8_offset_by_unit: Option<Vec<u32>>,
}

impl<'a> Source<'a> {
    pub fn new(code: &'a str, language: &str, root: Node<'_>) -> Self {
        let mut source = Self {
            code,
            utf8_offset_by_unit: (!code.is_ascii()).then(|| utf8_offsets(code)),
            spliced: None,
        };
        source.spliced = SplicedCText::new(&source, language, root);
        source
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

fn utf8_offsets(code: &str) -> Vec<u32> {
    let mut offsets = Vec::with_capacity(code.len() + 1);
    for (offset, character) in code.char_indices() {
        offsets.extend(std::iter::repeat_n(offset as u32, character.len_utf16()));
    }
    offsets.push(code.len() as u32);
    offsets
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

/// Whether the node stands for one source token. C# spells a contextual keyword used as a name
/// (`type`, `field`, `alias`) as an `identifier` or `implicit_parameter` wrapping the keyword token,
/// which still names a variable like any other identifier.
pub fn is_token(node: Node<'_>) -> bool {
    node.child_count() == 0 || matches!(node.kind_name(), "identifier" | "implicit_parameter")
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

/// A flat `else if` that stands for the `if` it continues instead of nesting one: Rust's
/// `else_clause` holding a condition (a final `else` holds only its block), and C++'s
/// `else_continuation` (a preprocessor conditional that closes an if block with `} else if ... {`,
/// leaving the branch body to its following siblings) holding an `if` token. The C++ check is on
/// the token because `else if consteval` has no `condition` field.
// Inlined into the recursive visit, its child scans enlarge every frame enough to cut the depth the
// Workers runtime's stack can measure by ~10%.
#[inline(never)]
pub fn is_else_if_clause(node: Node<'_>) -> bool {
    match node.kind_name() {
        "else_clause" => node.child_by_field_name("condition").is_some(),
        "else_continuation" => all_children(node)
            .iter()
            .any(|child| !child.is_named() && child.kind_name() == "if"),
        _ => false,
    }
}

/// Kotlin's `try { } catch { }` shares its node kind with Rust's `?` operator; only the Kotlin form
/// starts with the `try` keyword.
pub fn is_kotlin_try_expression(node: Node<'_>) -> bool {
    node.kind_name() == "try_expression"
        && node
            .child(0)
            .is_some_and(|keyword| !keyword.is_named() && keyword.kind_name() == "try")
}
