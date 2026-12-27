use tree_sitter::Node;

use crate::tree_index::{KindSet, NodeExt};
use crate::util::find_children_by_field_name;

pub const COMMENT_NODE_TYPES: &[&str] = &["comment", "line_comment", "block_comment"];

/// Nodes never counted positionally inside NCSS containers: metadata, empty statements, Ruby
/// heredoc bodies (tree-sitter emits them as siblings of the statement that opened the heredoc),
/// TRANSPARENT_WRAPPER_TYPES (their children count instead), Kotlin enum entries (Java enum
/// constants are not counted either), and Kotlin lambda parameters (siblings of the lambda's
/// statements). Kotlin's `try_expression` is excluded contextually below because Rust
/// shares its name: Rust's `?` operator must keep counting as a tail expression.
static POSITIONAL_EXCLUSION_KINDS: KindSet = KindSet::new(&[
    "attribute_item",
    "inner_attribute_item",
    "empty_statement",
    "heredoc_body",
    "parenthesized_statements",
    "attributed_declaration",
    "annotation",
    "file_annotation",
    "shebang",
    "enum_entry",
    "lambda_parameters",
]);

/// TypeScript member signatures count like Java interface members, but the same node types appear
/// inside object-type annotations (`let x: { a: number }`), which are part of one declaration, so
/// they only count directly under an interface body, or under a class body for the kinds in
/// CLASS_MEMBER_SIGNATURE_NODE_TYPES.
const INTERFACE_MEMBER_NODE_TYPES: &[&str] = &[
    "property_signature",
    "method_signature",
    "index_signature",
    "construct_signature",
    "call_signature",
];

/// Member signatures counted by their place in a TypeScript class body: method signatures without a
/// body (overloads, ambient classes) and index signatures (`static [key: string]: number;`).
const CLASS_MEMBER_SIGNATURE_NODE_TYPES: &[&str] = &["method_signature", "index_signature"];

/// An if-branch wrapped in one of these already counts through ncss_node_types; a bare
/// `alternative` (Java/Go put the else branch directly in the field) needs the extra `else` count.
const ELSE_CLAUSE_NODE_TYPES: &[&str] = &["else_clause", "elif_clause", "else", "elsif"];

const IF_NODE_TYPES: &[&str] = &["if_statement", "if_expression"];

/// C/C++ type specifiers only declare something when they carry a body (`struct S { ... }`);
/// without one they are mere type references inside other declarations.
const BODYLESS_NCSS_SPECIFIER_TYPES: &[&str] = &[
    "struct_specifier",
    "enum_specifier",
    "union_specifier",
    "class_specifier",
];

/// A node's own non-commenting source statement (NCSS) count, PMD-style: one per declaration,
/// statement, and clause (`else`, `case`/`default` label, `catch`, `finally`, try-with-resources
/// resource); `try` itself, braces, blank lines, and comments count 0. `parent` is the node's
/// `parent_node()`, looked up once by the caller and shared by every check.
pub fn ncss_contribution(
    node: Node<'_>,
    parent: Option<Node<'_>>,
    countable: &KindSet,
    containers: &KindSet,
    bare_body_parents: &KindSet,
) -> u64 {
    let mut clauses = 0;
    let own = visit_ncss(
        node,
        parent,
        countable,
        containers,
        bare_body_parents,
        |_| clauses += 1,
    );
    own + clauses
}

pub(crate) fn visit_ncss<'t>(
    node: Node<'t>,
    parent: Option<Node<'t>>,
    countable: &KindSet,
    containers: &KindSet,
    bare_body_parents: &KindSet,
    bare_clause: impl FnMut(Node<'t>),
) -> u64 {
    if !node.is_named()
        || COMMENT_NODE_TYPES.contains(&node.kind_name())
        || is_for_header_node(node, parent)
        || (node.kind_name() != "send_statement"
            && parent.is_some_and(|p| p.kind_name() == "communication_case")
            && is_field_of_parent(node, parent, "communication"))
    {
        return 0;
    }
    // A Kotlin accessor without a body (`private set`) only changes visibility and declares
    // nothing of its own, so it must not count through its node type.
    if (node.kind_name() == "getter" || node.kind_name() == "setter")
        && !crate::functions::is_implemented_function(node)
    {
        return 0;
    }

    let mut contribution = 0;
    // A Kotlin lambda holds its statements directly, so it is a container, yet it still counts where
    // it stands like any other expression.
    let positional = (is_in_container_position(parent, containers)
        || is_bare_body(node, parent, bare_body_parents))
        && (!containers.contains(node) || node.kind_name() == "lambda_literal")
        && !POSITIONAL_EXCLUSION_KINDS.contains(node)
        && !crate::util::is_kotlin_try_expression(node);
    if (counts_through_node_type(node, countable)
        || positional
        || counts_contextually(node, parent))
        && !is_declaration_wrapper(node, countable)
    {
        contribution += 1;
    }

    // A Rust `else if` clause also stands for the `if` that other grammars nest in their else
    // clause and charge separately.
    if crate::util::is_else_if_clause(node) {
        contribution += 1;
    }
    contribution += guarded_clause_count(node);

    visit_bare_alternatives(node, bare_clause);
    contribution
}

/// A C `guarded_block` continues a braced statement from inside a conditional group
/// (`#ifdef A` / `} else if (b) {`) and holds the `else` and the `if` that are nodes elsewhere.
fn guarded_clause_count(node: Node<'_>) -> u64 {
    if node.kind_name() != "guarded_block" {
        return 0;
    }
    let has_else = crate::util::all_children(node)
        .iter()
        .any(|child| child.kind_name() == "else");
    u64::from(has_else) + u64::from(node.child_by_field_name("condition").is_some())
}

fn visit_bare_alternatives<'t>(node: Node<'t>, mut bare_clause: impl FnMut(Node<'t>)) {
    if IF_NODE_TYPES.contains(&node.kind_name()) {
        for alternative in find_children_by_field_name(node, "alternative") {
            if !alternative.is_extra() && !ELSE_CLAUSE_NODE_TYPES.contains(&alternative.kind_name())
            {
                bare_clause(alternative);
            }
        }
    }
}

fn counts_through_node_type(node: Node<'_>, countable: &KindSet) -> bool {
    if !countable.contains(node) {
        return false;
    }
    if BODYLESS_NCSS_SPECIFIER_TYPES.contains(&node.kind_name()) {
        return node.child_by_field_name("body").is_some();
    }
    // A try-with-resources `resource` counts only when it declares a variable; `try (r)` reuses an
    // existing one and adds no statement (matching PMD).
    if node.kind_name() == "resource" {
        return node.child_by_field_name("name").is_some();
    }
    true
}

/// Ruby's `(foo; bar)` statement parentheses and Rust's attributes-plus-declaration pairs: their
/// children count when the wrapper itself sits in a container.
const TRANSPARENT_WRAPPER_TYPES: &[&str] = &["parenthesized_statements", "attributed_declaration"];

/// Direct container children count positionally, as do the children of TRANSPARENT_WRAPPER_TYPES
/// in that position.
fn is_in_container_position(parent: Option<Node<'_>>, containers: &KindSet) -> bool {
    let mut ancestor = parent;
    while let Some(current) = ancestor {
        if !TRANSPARENT_WRAPPER_TYPES.contains(&current.kind_name()) {
            return containers.contains(current);
        }
        ancestor = current.parent_node();
    }
    false
}

/// A braceless branch or loop body (`if (x) foo()`) stands for the single statement a braced body
/// would hold.
fn is_bare_body(node: Node<'_>, parent: Option<Node<'_>>, bare_body_parents: &KindSet) -> bool {
    parent.is_some_and(|parent| bare_body_parents.contains(parent))
        && ["consequence", "alternative", "body"]
            .iter()
            .any(|field_name| is_field_of_parent(node, parent, field_name))
}

/// `export const x = 1` nests a countable declaration inside `export_statement`; only the inner
/// declaration counts, mirroring how PMD counts one statement per declared entity.
fn is_declaration_wrapper(node: Node<'_>, countable: &KindSet) -> bool {
    if node.kind_name() != "export_statement" {
        return false;
    }
    node.child_by_field_name("declaration")
        .is_some_and(|declaration| {
            countable.contains(declaration) || declaration.kind_name() == "ambient_declaration"
        })
}

const FOR_HEADER_FIELD_NAMES: &[&str] =
    &["init", "initializer", "condition", "update", "increment"];

/// Statement-shaped nodes in a `for` header (`for (int i = 0; i < n; i++)`) are part of the loop
/// statement, which already counts; PMD does not count them separately. JavaScript parses the
/// condition as an `expression_statement` and Go parses the update as an `inc_statement`, so all
/// header fields must be excluded, not just the initializer.
fn is_for_header_node(node: Node<'_>, parent: Option<Node<'_>>) -> bool {
    let Some(parent) = parent else {
        return false;
    };
    // C++20 range-for initializers nest one level deeper: for_range_loop > init_statement > node.
    if parent.kind_name() == "init_statement"
        && parent
            .parent_node()
            .is_some_and(|grandparent| grandparent.kind_name() == "for_range_loop")
    {
        return true;
    }
    if parent.kind_name() != "for_statement"
        && parent.kind_name() != "for_clause"
        && parent.kind_name() != "for_range_loop"
    {
        return false;
    }
    FOR_HEADER_FIELD_NAMES.iter().any(|field_name| {
        find_children_by_field_name(parent, field_name)
            .iter()
            .any(|child| child.id() == node.id())
    })
}

/// Statements only countable by their position: constructs without a dedicated statement node.
fn counts_contextually(node: Node<'_>, parent: Option<Node<'_>>) -> bool {
    let parent_kind = parent.map(|parent| parent.kind_name());
    // A Java instance initializer is a bare `block` in the class body; PMD counts it like the
    // `static_initializer` declaration it parallels.
    if node.kind_name() == "block" && parent_kind == Some("class_body") {
        return true;
    }
    if is_typescript_member_signature(node, parent_kind) {
        return true;
    }
    // A braceless Rust match-arm body (`1 => foo()`) has no expression_statement wrapper; count the
    // value expression so braced and unbraced arms measure alike.
    if parent_kind == Some("match_arm")
        && node.kind_name() != "block"
        && is_field_of_parent(node, parent, "value")
    {
        return true;
    }
    // A Ruby endless method (`def f(x) = expr`) stores its single-statement body directly in the
    // `body` field instead of a positional `body_statement` container.
    if (parent_kind == Some("method") || parent_kind == Some("singleton_method"))
        && node.kind_name() != "body_statement"
        && is_field_of_parent(node, parent, "body")
    {
        return true;
    }
    match node.kind_name() {
        "call_expression" => {
            crate::tree_index::language_name() == "cpp" && is_cpp_macro_statement(node)
        }
        "friend_declaration" => !crate::util::named_children(node)
            .iter()
            .any(|child| matches!(child.kind_name(), "declaration" | "function_definition")),
        "macro_invocation" => {
            let item_parent = match parent {
                Some(wrapper) if wrapper.kind_name() == "attributed_declaration" => {
                    wrapper.parent_node()
                }
                _ => parent,
            };
            item_parent
                .is_some_and(|item| matches!(item.kind_name(), "source_file" | "declaration_list"))
        }
        "field_declaration" => {
            is_go_declared_type_body(parent.and_then(|p| p.parent_node()), "struct_type")
        }
        "method_elem" | "method_spec" | "type_elem" => {
            is_go_declared_type_body(parent, "interface_type")
        }
        _ => false,
    }
}

fn is_cpp_macro_statement(mut node: Node<'_>) -> bool {
    while let Some(parent) = node.parent_node() {
        match parent.kind_name() {
            "compound_statement" => return true,
            "case_statement" => {
                return parent.child_by_field_name("value") != Some(node)
                    && parent.child_by_field_name("end_value") != Some(node);
            }
            "preproc_if" | "preproc_elif"
                if parent.child_by_field_name("condition") == Some(node) =>
            {
                return false
            }
            "preproc_if" | "preproc_ifdef" | "preproc_elif" | "preproc_elifdef"
            | "preproc_else" => node = parent,
            _ => return false,
        }
    }
    false
}

fn is_typescript_member_signature(node: Node<'_>, parent_kind: Option<&str>) -> bool {
    match parent_kind {
        Some("interface_body") => INTERFACE_MEMBER_NODE_TYPES.contains(&node.kind_name()),
        Some("class_body") => CLASS_MEMBER_SIGNATURE_NODE_TYPES.contains(&node.kind_name()),
        _ => false,
    }
}

fn is_go_declared_type_body(type_node: Option<Node<'_>>, expected_kind: &str) -> bool {
    let Some(type_node) = type_node.filter(|type_node| type_node.kind_name() == expected_kind)
    else {
        return false;
    };
    type_node.parent_node().is_some_and(|parent| {
        parent.kind_name() == "type_spec" || parent.kind_name() == "type_alias"
    })
}

fn is_field_of_parent(node: Node<'_>, parent: Option<Node<'_>>, field_name: &str) -> bool {
    let Some(parent) = parent else {
        return false;
    };
    find_children_by_field_name(parent, field_name)
        .iter()
        .any(|child| child.id() == node.id())
}
