use super::{Directive, Header};
use crate::types::FunctionMetrics;
use std::collections::BTreeMap;

pub(super) fn components(headers: &[Header], functions: &[FunctionMetrics]) -> Vec<usize> {
    let mut bodies: Vec<_> = functions
        .iter()
        .filter_map(|f| f.body_span.clone())
        .collect();
    bodies.sort_unstable_by_key(|r| (r.start, std::cmp::Reverse(r.end)));
    let mut outer = Vec::new();
    let mut end = 0;
    for body in bodies {
        if body.start >= end {
            end = body.end;
            outer.push(body);
        }
    }
    classify(headers, &outer).unwrap_or_else(|| vec![0; headers.len()])
}

// Each component owns complete function bodies and all occurrences of its input symbols.
// Definitions, validity constraints and conditionals spanning bodies need a joint search.
fn classify(headers: &[Header], bodies: &[std::ops::Range<usize>]) -> Option<Vec<usize>> {
    let mut parents: Vec<_> = (0..bodies.len()).collect();
    let mut symbols = BTreeMap::new();
    let mut owners = Vec::with_capacity(headers.len());
    let mut depth = 0;
    for header in headers {
        let owner = bodies
            .partition_point(|b| b.start < header.range.start)
            .checked_sub(1)?;
        if header.range.end > bodies[owner].end || depth > 0 && owners.last() != Some(&owner) {
            return None;
        }
        owners.push(owner);
        match &header.directive {
            Directive::If(tokens) | Directive::Elif(tokens) => {
                union_symbols(tokens, owner, &mut symbols, &mut parents)?;
                depth += usize::from(matches!(header.directive, Directive::If(_)));
            }
            Directive::End => depth -= 1,
            Directive::Else => {}
            _ => return None,
        }
    }
    let mut indices = BTreeMap::new();
    for owner in &mut owners {
        let index = indices.len();
        *owner = *indices.entry(root(&mut parents, *owner)).or_insert(index);
    }
    Some(owners)
}

fn root(parents: &mut [usize], mut id: usize) -> usize {
    while parents[id] != id {
        parents[id] = parents[parents[id]];
        id = parents[id];
    }
    id
}

fn union_symbols<'a>(
    tokens: &'a [String],
    owner: usize,
    symbols: &mut BTreeMap<&'a String, usize>,
    parents: &mut [usize],
) -> Option<()> {
    for token in tokens {
        if matches!(
            token.as_str(),
            "defined" | "true" | "false" | "!" | "&&" | "||" | "(" | ")" | "==" | "!="
        ) || token.parse::<u64>().is_ok()
        {
            continue;
        }
        if !token.starts_with(|c: char| c == '_' || c.is_alphabetic()) {
            return None;
        }
        if let Some(other) = symbols.insert(token, owner) {
            let left = root(parents, owner);
            let right = root(parents, other);
            parents[left] = right;
        }
    }
    Some(())
}
