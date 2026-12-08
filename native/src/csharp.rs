use crate::measure::parse_ranges;
use crate::util::Source;
use rustc_hash::FxHashSet;
use tree_sitter::Node;

pub(crate) fn join_groups(
    parser: &mut tree_sitter::Parser,
    utf16: &[u16],
    source: &Source<'_>,
    mut tree: tree_sitter::Tree,
    groups: Vec<Vec<std::ops::Range<usize>>>,
    mut accepted: Vec<std::ops::Range<usize>>,
) -> Result<tree_sitter::Tree, String> {
    let mut errors = parse_errors(tree.root_node());
    let mut batches = vec![groups.iter().collect::<Vec<_>>()];
    while let Some(batch) = batches.pop().filter(|batch| !batch.is_empty()) {
        let previous = accepted.len();
        for group in &batch {
            accepted.extend(group.iter().cloned());
            crate::cpp::omit_repeated_arm_boundaries(source.code, group, &mut accepted);
        }
        let ranges = crate::util::included_ranges(source.code, accepted.clone());
        let candidate = parse_ranges(parser, utf16, &ranges)?;
        let next_errors = parse_errors(candidate.root_node());
        let rejected = incomplete_csharp_groups(
            source,
            candidate.root_node(),
            &batch,
            next_errors.difference(&errors).map(|e| e.0),
        );
        if next_errors.len() <= errors.len() && rejected.is_empty() {
            tree = candidate;
            errors = next_errors;
        } else {
            accepted.truncate(previous);
            if !rejected.is_empty() {
                let remainder: Vec<_> = batch
                    .into_iter()
                    .enumerate()
                    .filter_map(|(i, group)| (!rejected.contains(&i)).then_some(group))
                    .collect();
                if !remainder.is_empty() {
                    batches.push(remainder);
                }
            } else if batch.len() > 1 {
                let mut left = batch;
                let right = left.split_off(left.len() / 2);
                batches.extend([right, left]);
            }
        }
    }
    Ok(tree)
}

fn parse_errors(root: Node<'_>) -> FxHashSet<(usize, usize, u16)> {
    if !root.has_error() {
        return FxHashSet::default();
    }
    let mut errors = FxHashSet::default();
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        if node.is_error() || node.is_missing() {
            errors.insert((node.start_byte(), node.end_byte(), node.kind_id()));
        }
        pending.extend(node.children(&mut node.walk()).filter(Node::has_error));
    }
    errors
}

fn incomplete_csharp_groups(
    source: &Source<'_>,
    root: Node<'_>,
    groups: &[&Vec<std::ops::Range<usize>>],
    new_errors: impl Iterator<Item = usize>,
) -> FxHashSet<usize> {
    let bounds = csharp_arm_bounds(groups);
    let owner = |start| {
        bounds
            .partition_point(|(position, _)| *position <= start)
            .checked_sub(1)
            .and_then(|i| bounds[i].1)
    };
    let mut rejected: FxHashSet<usize> = new_errors
        .filter_map(|start| owner(source.utf8_offset(start)).map(|(_, group)| group))
        .collect();
    let mut pending: Vec<_> = root.named_children(&mut root.walk()).collect();
    while let Some(node) = pending.pop() {
        if node.kind().starts_with("preproc_") {
            continue;
        }
        let start = source.utf8_offset(node.start_byte());
        if let Some((limit, group)) = owner(start) {
            let end = node
                .child_by_field_name("consequence")
                .filter(|_| node.kind() == "if_statement")
                .unwrap_or(node)
                .end_byte();
            if source.utf8_offset(end) > limit {
                rejected.insert(group);
            }
        }
        pending.extend(node.named_children(&mut node.walk()));
    }
    rejected
}

type ArmBoundary = (usize, Option<(usize, usize)>);
fn csharp_arm_bounds(groups: &[&Vec<std::ops::Range<usize>>]) -> Vec<ArmBoundary> {
    // Nested conditionals overlap. A node must fit the earliest closing arm active at its start.
    let mut events = Vec::new();
    for (group, pair) in groups
        .iter()
        .enumerate()
        .flat_map(|(i, group)| group.windows(2).map(move |pair| (i, pair)))
    {
        let (start, end) = (pair[0].end, pair[1].start);
        if start < end {
            events.extend([(start, true, (end, group)), (end, false, (end, group))]);
        }
    }
    events.sort_unstable();
    let mut active = std::collections::BTreeSet::new();
    let mut bounds = Vec::with_capacity(events.len());
    for (position, open, end) in events {
        if open {
            active.insert(end);
        } else {
            active.remove(&end);
        }
        bounds.push((position, active.first().copied()));
    }
    bounds
}

pub(crate) fn directives(code: &str) -> Vec<(std::ops::Range<usize>, String, String)> {
    let mut lines = Vec::new();
    let mut offset = 0;
    for line in code.split_inclusive(['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}']) {
        let end = offset + line.len();
        let trimmed = line.trim_start_matches('\u{feff}').trim_start();
        if let Some(tail) = trimmed.strip_prefix('#') {
            let (word, arg) = crate::cpp::Tokens::directive_parts(
                tail.trim_end_matches(['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}']),
            );
            lines.push((end - trimmed.len()..end, word, arg));
        }
        offset = end;
    }
    if lines.is_empty() {
        return lines;
    }
    // Expose both arms to the C# lexer. Changing a marker inside a literal preserves its delimiters.
    let mut visible = code.as_bytes().to_vec();
    for (span, word, _) in &lines {
        if matches!(word.as_str(), "if" | "elif" | "else" | "endif") {
            visible[span.start] = b'_';
        }
    }
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&tree_sitter_c_sharp::LANGUAGE.into())
        .expect("linked C# grammar");
    let tree = parser.parse(&visible).expect("C# lexical view");
    let root = tree.root_node();
    lines.retain(|(span, _, _)| !inside_literal(root, span.start));
    lines
}

fn inside_literal(root: Node<'_>, offset: usize) -> bool {
    let mut node = root.descendant_for_byte_range(offset, offset + 1);
    while let Some(current) = node {
        match current.kind() {
            "comment"
            | "character_literal"
            | "string_literal"
            | "verbatim_string_literal"
            | "raw_string_literal"
            | "string_content"
            | "interpolation_format_clause"
            | "interpolated_string_expression" => return true,
            "interpolation" => return false,
            _ => node = current.parent(),
        }
    }
    false
}
