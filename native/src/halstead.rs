use crate::tree_index::{KindSet, NodeExt};
use crate::types::HalsteadCounts;
use crate::util::{all_children, is_token, node_text, Source};
use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::OnceLock;
use tree_sitter::Node;

const OPERATOR_TEXTS: &[&str] = &[
    "+",
    "-",
    "*",
    "/",
    "%",
    "**",
    "=",
    "+=",
    "-=",
    "*=",
    "/=",
    "%=",
    "==",
    "!=",
    "===",
    "!==",
    "<",
    "<=",
    ">",
    ">=",
    "!",
    "~",
    "&",
    "|",
    "^",
    "++",
    "--",
    "<<",
    ">>",
    ">>>",
    "=>",
    "**=",
    "<<=",
    ">>=",
    ">>>=",
    "&=",
    "|=",
    "^=",
    "&&=",
    "||=",
    "??=",
    "??",
    "?.",
    "?",
    "//",
    "//=",
    "@",
    "@=",
    ":=",
    "<-",
    "<=>",
    "=~",
    "..",
    "...",
    "..=",
    "&&",
    "||",
    "!~",
    "&^",
    "&^=",
    "&.",
    // Kotlin elvis, not-null assertion, negated containment/type checks, safe cast, and labeled
    // jumps (single tokens in the grammar: `break@`, `continue@`, `return@`).
    "?:",
    "!!",
    "!in",
    "!is",
    "as?",
    "break@",
    "continue@",
    "return@",
    // C# `default(T)`/`default`; the same token labels switch sections, which do not count.
    "default",
    // Member access/qualification are classical Halstead operators; `->` also captures
    // Python/Rust return-type arrows, consistent with the counted `=>`.
    ".",
    "->",
    "::",
    "->*",
    ".*",
    "sizeof",
    "alignof",
    "defined?",
    "as",
    // C++ alternative operator tokens parse as anonymous leaves like their symbolic forms.
    "bitand",
    "bitor",
    "xor",
    "compl",
    "and_eq",
    "or_eq",
    "xor_eq",
    "not_eq",
    "and",
    "or",
    "not",
    "in",
    "is",
    "instanceof",
    "typeof",
    "new",
    "delete",
    "return",
    "throw",
    "raise",
    "yield",
    "await",
    "co_await",
    "co_yield",
    "co_return",
    "break",
    "continue",
];

pub(crate) static OPERAND_KINDS: KindSet = KindSet::new(&[
    "identifier",
    "macro_specifier",
    "implicit_parameter",
    "property_identifier",
    "field_identifier",
    "type_identifier",
    "constant",
    "instance_variable",
    "class_variable",
    "global_variable",
    "simple_symbol",
    "self",
    "this",
    "this_expression",
    "super",
    "super_expression",
    "base",
    // C/C++/C# built-in types are leaves of their own node type, unlike the `type_identifier` of Go and Rust.
    "primitive_type",
    "predefined_type",
    "boolean_type",
    "void_type",
    "auto",
    "number",
    "integer",
    "float",
    "integer_literal",
    "float_literal",
    "real_literal",
    "int_literal",
    "rune_literal",
    "imaginary_literal",
    "number_literal",
    "decimal_integer_literal",
    "hex_integer_literal",
    "octal_integer_literal",
    "binary_integer_literal",
    "decimal_floating_point_literal",
    "hex_floating_point_literal",
    "string",
    "string_literal",
    "verbatim_string_literal",
    "string_fragment",
    "multiline_string_fragment",
    "string_content",
    "string_literal_content",
    "raw_string_content",
    "template_string",
    "char_literal",
    "character",
    "true",
    "false",
    "boolean_literal",
    "null",
    "null_literal",
    "undefined",
    "nil",
    "none",
]);

/// Nodes counted as one Halstead operand without descending.
/// `character_literal` is a leaf in Java but wraps its content in C# and Kotlin.
static ATOMIC_OPERAND_KINDS: KindSet = KindSet::new(&[
    "interpreted_string_literal",
    "character_literal",
    "regex",
    "user_defined_literal",
    "integral_type",
    "floating_point_type",
    "sized_type_specifier",
    "placeholder_type_specifier",
]);

fn operator_texts() -> &'static FxHashSet<&'static str> {
    static SET: OnceLock<FxHashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| OPERATOR_TEXTS.iter().copied().collect())
}

/// Node kinds spelled like an operator.
static OPERATOR_KINDS: KindSet = KindSet::new(OPERATOR_TEXTS);

/// Halstead operator and operand occurrences by text.
#[derive(Default)]
struct HalsteadTally<'a> {
    operators: FxHashMap<&'a str, u64>,
    operands: FxHashMap<&'a str, u64>,
}

impl<'a> HalsteadTally<'a> {
    fn counts(&self) -> HalsteadCounts {
        HalsteadCounts {
            distinct_operators: self.operators.len(),
            distinct_operands: self.operands.len(),
            total_operators: self.operators.values().sum(),
            total_operands: self.operands.values().sum(),
        }
    }

    fn absorb(&mut self, other: HalsteadTally<'a>) {
        for (text, count) in other.operators {
            *self.operators.entry(text).or_insert(0) += count;
        }
        for (text, count) in other.operands {
            *self.operands.entry(text).or_insert(0) += count;
        }
    }
}

/// Halstead counts of the subtree of `root` and, by node id, of each function in `functions`.
pub(crate) fn measure_halstead<'a>(
    root: Node<'a>,
    functions: &[Node<'a>],
    code: &'a Source<'_>,
) -> (HalsteadCounts, FxHashMap<usize, HalsteadCounts>) {
    let (counts, mut by_function) =
        count_halstead(root, &functions.iter().map(Node::id).collect(), code);
    for function in functions {
        // The walk counts atomic operands and tokens without descending into them and skips
        // comments, any of which can hold a function (a C++ lambda in a constrained `auto` type).
        by_function
            .entry(function.id())
            .or_insert_with(|| count_halstead(*function, &FxHashSet::default(), code).0);
    }
    (counts, by_function)
}

/// Halstead counts of the subtree of `root` and, by node id, of each function in `function_ids`
/// whose subtree the walk enters: a function's tokens are counted the same wherever the walk
/// starts, so its tally is kept apart while its subtree is walked and then joins the enclosing one.
pub(crate) fn count_halstead<'a>(
    root: Node<'a>,
    function_ids: &FxHashSet<usize>,
    code: &'a Source<'_>,
) -> (HalsteadCounts, FxHashMap<usize, HalsteadCounts>) {
    let mut tallies = vec![HalsteadTally::default()];
    let mut by_function = FxHashMap::default();
    let mut pending = vec![(root, false)];
    while let Some((node, closing)) = pending.pop() {
        if closing {
            let tally = tallies.pop().expect("opened function");
            by_function.insert(node.id(), tally.counts());
            tallies.last_mut().expect("parent tally").absorb(tally);
            continue;
        }
        if !count_halstead_token(node, code, tallies.last_mut().expect("current tally")) {
            continue;
        }
        if function_ids.contains(&node.id()) {
            tallies.push(HalsteadTally::default());
            pending.push((node, true));
        }
        pending.extend(
            all_children(node)
                .into_iter()
                .rev()
                .map(|child| (child, false)),
        );
    }
    (tallies[0].counts(), by_function)
}

/// Counts the node into `tally` if it is a token or an atomic operand, returning whether its
/// children are to be counted instead.
fn count_halstead_token<'a>(
    node: Node<'_>,
    code: &'a Source<'_>,
    tally: &mut HalsteadTally<'a>,
) -> bool {
    if node.kind_name() == "preproc_inactive" {
        count_inactive_halstead(node, code, tally);
        return false;
    }
    visit_halstead_token(node, code, |operator, text| {
        let counts = if operator {
            &mut tally.operators
        } else {
            &mut tally.operands
        };
        *counts.entry(text).or_insert(0) += 1;
    })
}

pub(crate) fn visit_halstead_token<'a>(
    node: Node<'_>,
    code: &'a Source<'_>,
    mut count: impl FnMut(bool, &'a str),
) -> bool {
    if matches!(
        node.kind_name(),
        "comment" | "line_comment" | "block_comment"
    ) || is_python_future_module(node, code)
        || crate::util::is_non_operand_identifier(node, code)
    {
        return false;
    }

    if is_builtin_type(node) && in_c_typedef(node) {
        let Some(last) = typedef_operand_end(node) else {
            return false;
        };
        if last != node {
            count(
                false,
                crate::util::source_text(node.start_byte(), last.end_byte(), code),
            );
            return false;
        }
    }
    if is_atomic_operand(node) {
        count(false, node_text(node, code));
        return false;
    }

    // Operators are counted from leaf tokens only: keyword-named nodes always contain a
    // same-text anonymous keyword leaf, so counting the named node as well would double-count.
    if !is_token(node) {
        return true;
    }
    let text = node_text(node, code);
    // Operands win over text matches so identifiers spelled like word operators stay operands;
    // C# `nameof(x)` is the one keyword operator the grammar parses as a plain callee.
    if is_csharp_nameof_callee(node, text) {
        count(true, text);
    } else if OPERAND_KINDS.contains(node) {
        count(false, text);
    } else if let Some(key) = operator_key(node, text) {
        count(true, key);
    }
    false
}

fn operator_key<'a>(node: Node<'_>, text: &'a str) -> Option<&'a str> {
    if !(operator_texts().contains(text) || OPERATOR_KINDS.contains(node))
        || !is_countable_contextual_token(node, text)
    {
        return None;
    }
    Some(if text.is_empty() {
        operator_texts()
            .get(node.kind_name())
            .copied()
            .unwrap_or(text)
    } else {
        text
    })
}

fn is_builtin_type(node: Node<'_>) -> bool {
    matches!(
        node.kind_name(),
        "sized_type_specifier" | "primitive_type" | "bit_int_specifier"
    )
}

fn in_c_typedef(node: Node<'_>) -> bool {
    crate::tree_index::language_name() == "c"
        && std::iter::successors(node.parent_node(), |n| n.parent_node())
            .find(|n| !n.kind_name().starts_with("preproc_"))
            .is_some_and(|n| n.kind_name() == "type_definition")
}

// C typedefs expose one type field per word. Group siblings within an arm, never across directives.
fn typedef_operand_end(node: Node<'_>) -> Option<Node<'_>> {
    if std::iter::successors(node.prev_sibling(), Node::prev_sibling)
        .find(|n| !is_type_separator(*n))
        .is_some_and(is_builtin_type)
    {
        return None;
    }
    let last = std::iter::successors(node.next_sibling(), Node::next_sibling)
        .take_while(|&n| is_builtin_type(n) || is_type_separator(n))
        .filter(|&n| is_builtin_type(n))
        .last()
        .unwrap_or(node);
    Some(last)
}

fn is_type_separator(node: Node<'_>) -> bool {
    matches!(node.kind_name(), "comment" | "type_qualifier")
}

#[inline(never)]
fn count_inactive_halstead<'a>(
    node: Node<'_>,
    code: &'a Source<'_>,
    tally: &mut HalsteadTally<'a>,
) {
    code.visit_inactive_syntax(node, |n, _| count_halstead_token(n, code, tally));
}

pub(crate) fn is_atomic_operand(node: Node<'_>) -> bool {
    ATOMIC_OPERAND_KINDS.contains(node)
        || (matches!(node.kind_name(), "file" | "line" | "encoding")
            && crate::tree_index::language_name() == "ruby")
        || (node.kind_name() == "raw_string_literal"
            && matches!(crate::tree_index::language_name(), "go" | "csharp"))
}

/// tree-sitter-c-sharp parses `nameof(x)` as an invocation of an identifier named `nameof`.
fn is_csharp_nameof_callee(node: Node<'_>, text: &str) -> bool {
    text == "nameof"
        && node.kind_name() == "identifier"
        && node.parent_node().is_some_and(|parent| {
            parent.kind_name() == "invocation_expression"
                && parent
                    .child_by_field_name("function")
                    .is_some_and(|callee| callee.id() == node.id())
        })
}

/// `from __future__` spells a compiler directive, not a module the code uses.
fn is_python_future_module(node: Node<'_>, code: &Source<'_>) -> bool {
    node.kind_name() == "identifier"
        && node_text(node, code) == "__future__"
        && node.parent_node().is_some_and(|name| {
            name.parent_node().is_some_and(|parent| {
                parent.kind_name() == "import_from_statement"
                    && parent
                        .child_by_field_name("module_name")
                        .is_some_and(|module| module.id() == name.id())
            })
        })
}

/// Ternary/conditional and Rust try parents make `?` an operator; TS optional markers do not.
const QUESTION_OPERATOR_PARENT_TYPES: &[&str] = &[
    "ternary_expression",
    "conditional_expression",
    "conditional",
    "try_expression",
    // TypeScript conditional types (`T extends U ? X : Y`) select like a ternary.
    "conditional_type",
    // C# null-conditional access (`a?.b`).
    "conditional_access_expression",
];

fn is_countable_contextual_token(node: Node<'_>, text: &str) -> bool {
    if text == "@" {
        // Python matrix multiplication only; decorator/annotation `@` marks are not operators.
        let parent_type = node.parent_node().map(|parent| parent.kind_name());
        return parent_type == Some("binary_operator")
            || parent_type == Some("augmented_assignment");
    }
    if text == "default" {
        return node
            .parent_node()
            .is_some_and(|parent| parent.kind_name() == "default_expression");
    }
    if matches!(text, "-" | "+") {
        // The sign of a TypeScript mapped type's `-?:`/`+?:` marks optionality.
        return !node.parent_node().is_some_and(|parent| {
            matches!(
                parent.kind_name(),
                "omitting_type_annotation" | "adding_type_annotation"
            )
        });
    }
    if text != "?" {
        return true;
    }
    node.parent_node()
        .is_some_and(|parent| QUESTION_OPERATOR_PARENT_TYPES.contains(&parent.kind_name()))
}
