use super::{Directive, Group, Header, LanguageSets, StatementRegion};
use std::ops::Range;
use tree_sitter::Node;

pub(super) fn record(
    groups: &mut [Group],
    headers: &[Header],
    root: Node,
    text: &[u8],
    sets: &LanguageSets,
) {
    for group in groups.iter_mut().filter(|g| g.splittable) {
        let start = group.tests[0];
        if headers[start + 1..group.end]
            .iter()
            .any(|h| !matches!(h.directive, Directive::Elif(_) | Directive::Else))
        {
            group.splittable = false;
            continue;
        }
        let span = headers[start].range.end..headers[group.end].range.start;
        let arm = &text[span.clone()];
        let Some(first) = arm.iter().position(|b| !b.is_ascii_whitespace()) else {
            continue;
        };
        let last = arm.iter().rposition(|b| !b.is_ascii_whitespace()).unwrap() + 1;
        let block = statement_block(root, span.start + first..span.start + last, sets);
        if block.is_none()
            || group
                .statements
                .as_ref()
                .is_some_and(|old| Some(old) != block.as_ref())
        {
            group.splittable = false;
            group.statements = None;
        } else {
            group.statements = block;
        }
    }
}

fn statement_block(root: Node, span: Range<usize>, sets: &LanguageSets) -> Option<StatementRegion> {
    let mut node = root.descendant_for_byte_range(span.start, span.start + 1)?;
    loop {
        let parent = node.parent()?;
        if matches!(parent.kind(), "block" | "compound_statement") {
            break;
        }
        node = parent;
    }
    if !node.is_named() || node.start_byte() != span.start {
        return None;
    }
    let parent = node.parent()?;
    let function = std::iter::successors(Some(parent), |n| n.parent())
        .find(|&n| sets.function_nodes.contains(n))?;
    if function.has_error() {
        return None;
    }
    loop {
        if node.end_byte() > span.end || !is_statement(node, sets) {
            return None;
        }
        if node.end_byte() == span.end {
            return Some(StatementRegion {
                block: parent.byte_range(),
                function: function.byte_range(),
            });
        }
        node = node.next_named_sibling()?;
    }
}

fn is_statement(node: Node, sets: &LanguageSets) -> bool {
    if !node.is_extra()
        && !node.kind().ends_with("_statement")
        && !matches!(node.kind(), "block" | "declaration")
    {
        return false;
    }
    let mut nodes = vec![node];
    while let Some(n) = nodes.pop() {
        if sets.function_nodes.contains(n)
            || (n.kind().contains("declaration")
                && !matches!(
                    n.kind(),
                    "declaration" | "local_declaration_statement" | "variable_declaration"
                ))
            || n.kind().contains("lambda")
        {
            return false;
        }
        nodes.extend(n.named_children(&mut n.walk()));
    }
    true
}
