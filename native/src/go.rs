use std::ops::Range;

use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::tree_index::{visit_named_nodes, NodeExt};
use crate::util::{find_children_by_field_name, named_children, node_text, Source};

#[derive(Default)]
pub struct Bindings {
    variables: FxHashMap<String, Vec<Range<usize>>>,
    functions: FxHashSet<String>,
}

enum Value {
    Variable,
    Function,
}

pub fn is_constant(node: Node<'_>, code: &Source<'_>) -> bool {
    match node_text(node, code) {
        "iota" => ancestors(node).any(|ancestor| ancestor.kind_name() == "const_spec"),
        "nil" | "true" | "false" => bound_value(node, code).is_none(),
        _ => false,
    }
}

pub fn is_type_position(mut node: Node<'_>, code: &Source<'_>) -> bool {
    if crate::tree_index::language_name() != "go" {
        return false;
    }
    let mut instantiation = None;
    while let Some(parent) = node.parent_node() {
        match parent.kind_name() {
            "index_expression" => {
                if node.kind_name() == "selector_expression"
                    && parent.child_by_field_name("operand") == Some(node)
                {
                    instantiation = None;
                } else {
                    instantiation = Some(parent);
                }
            }
            _ if wraps_type(parent) => {}
            "call_expression" => {
                return instantiation.is_some_and(|index| {
                    parent.child_by_field_name("function") == Some(node)
                        && !is_value_index(index, code)
                })
            }
            "composite_literal" => return parent.child_by_field_name("type") == Some(node),
            "argument_list" => return is_allocation_type(parent, node, code),
            _ => return false,
        }
        node = parent;
    }
    false
}

fn is_allocation_type(parent: Node<'_>, node: Node<'_>, code: &Source<'_>) -> bool {
    parent
        .parent_node()
        .and_then(|call| call.child_by_field_name("function"))
        .is_some_and(|callee| {
            let name = node_text(callee, code);
            matches!(name, "make" | "new")
                && bound_value(callee, code).is_none()
                && (name == "make" || bound_value(node, code).is_none())
        })
        && std::iter::successors(node.prev_named_sibling(), Node::prev_named_sibling)
            .all(|sibling| sibling.kind_name() == "comment")
}

fn is_value_index(index: Node<'_>, code: &Source<'_>) -> bool {
    let Some(mut key) = index.child_by_field_name("index") else {
        return true;
    };
    while wraps_type(key) {
        let Some(inner) = named_children(key)
            .into_iter()
            .find(|child| !child.is_extra())
        else {
            return true;
        };
        key = inner;
    }
    match key.kind_name() {
        "identifier" | "selector_expression" | "index_expression" => {
            bound_value(key, code).is_some()
                || index
                    .child_by_field_name("operand")
                    .is_some_and(|base| matches!(bound_value(base, code), Some(Value::Variable)))
        }
        kind => !kind.ends_with("_type"),
    }
}

fn wraps_type(node: Node<'_>) -> bool {
    node.kind_name() == "parenthesized_expression"
        || (node.kind_name() == "unary_expression"
            && node.child(0).is_some_and(|op| op.kind_name() == "*"))
}

fn bound_value(mut node: Node<'_>, code: &Source<'_>) -> Option<Value> {
    while let Some(operand) = node.child_by_field_name("operand") {
        node = operand;
    }
    let bindings = code.go_bindings.get_or_init(|| {
        let mut bindings = Bindings::default();
        let root = ancestors(node).last().unwrap_or(node);
        visit_named_nodes(root, |candidate| {
            record_bindings(&mut bindings, candidate, code)
        });
        bindings
    });
    let name = node_text(node, code);
    if bindings.variables.get(name).is_some_and(|ranges| {
        ranges
            .iter()
            .any(|range| range.contains(&node.start_byte()))
    }) {
        return Some(Value::Variable);
    }
    bindings.functions.contains(name).then_some(Value::Function)
}

fn record_bindings(bindings: &mut Bindings, declaration: Node<'_>, code: &Source<'_>) {
    let names = match declaration.kind_name() {
        "function_declaration" => {
            if let Some(name) = declaration.child_by_field_name("name") {
                bindings.functions.insert(node_text(name, code).to_owned());
            }
            return;
        }
        "type_switch_statement" => return record_switch_alias(bindings, declaration, code),
        "parameter_declaration" | "variadic_parameter_declaration" | "var_spec" | "const_spec" => {
            find_children_by_field_name(declaration, "name")
        }
        "short_var_declaration" | "range_clause" => declaration
            .child_by_field_name("left")
            .map(named_children)
            .unwrap_or_default(),
        _ => return,
    };
    let Some(scope) = ancestors(declaration).find(|node| {
        matches!(
            node.kind_name(),
            "block"
                | "for_statement"
                | "if_statement"
                | "expression_switch_statement"
                | "type_switch_statement"
                | "expression_case"
                | "type_case"
                | "default_case"
                | "communication_case"
                | "function_declaration"
                | "method_declaration"
                | "method_elem"
                | "func_literal"
                | "function_type"
                | "source_file"
        )
    }) else {
        return;
    };
    for name in names
        .into_iter()
        .filter(|name| name.kind_name() == "identifier")
    {
        let ranges = bindings
            .variables
            .entry(node_text(name, code).to_owned())
            .or_default();
        if scope.kind_name() == "source_file" {
            ranges.push(scope.byte_range());
        } else {
            ranges.push(name.byte_range());
            ranges.push(declaration.end_byte()..scope.end_byte());
        }
    }
}

fn record_switch_alias(bindings: &mut Bindings, switch: Node<'_>, code: &Source<'_>) {
    let Some(alias) = switch.child_by_field_name("alias").and_then(|list| {
        named_children(list)
            .into_iter()
            .find(|node| node.kind_name() == "identifier")
    }) else {
        return;
    };
    let ranges = bindings
        .variables
        .entry(node_text(alias, code).to_owned())
        .or_default();
    ranges.push(alias.byte_range());
    for case in named_children(switch) {
        if matches!(case.kind_name(), "type_case" | "default_case") {
            ranges.extend(
                named_children(case)
                    .into_iter()
                    .filter(|node| node.kind_name() == "statement_list")
                    .map(|body| body.byte_range()),
            );
        }
    }
}

fn ancestors(node: Node<'_>) -> impl Iterator<Item = Node<'_>> {
    std::iter::successors(node.parent_node(), |ancestor| ancestor.parent_node())
}
