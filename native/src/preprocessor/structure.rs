mod statements;
use super::{Directive, Header};
use crate::complexity::LanguageSets;
use std::ops::Range;

pub(super) struct Group {
    pub tests: Vec<usize>,
    pub end: usize,
    pub parent: Option<usize>,
    arms: Vec<Arm>,
    width: usize,
    pub statements: Option<StatementRegion>,
    pub neutral: bool,
    pub changes_environment: bool,
    splittable: bool,
}

#[derive(PartialEq)]
pub(super) struct StatementRegion {
    block: Range<usize>,
    pub function: Range<usize>,
}

#[derive(Default)]
struct Arm {
    width: usize,
}

pub(super) struct Structure {
    pub scopes: Vec<Range<usize>>,
    pub relevant: Vec<bool>,
    pub groups: Vec<Group>,
    pub gates: Vec<usize>,
    pub complete: bool,
}

impl Structure {
    pub fn read(code: &str, headers: &[Header], language: &str) -> Result<Self, String> {
        let (groups, starts, width) = branches(headers);
        let mut result = Self {
            scopes: Vec::new(),
            relevant: vec![true; headers.len()],
            groups,
            gates: Vec::new(),
            complete: false,
        };
        if code.len().saturating_mul(width) > 128 * 1024 * 1024 {
            return Ok(result);
        }
        let definition = crate::languages::find_language(language).unwrap();
        let sets = LanguageSets::of(definition);
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&definition.grammar())
            .map_err(|e| e.to_string())?;
        let mut effects = Vec::new();
        for view in 0..width {
            let text = result.project(code, headers, &starts, view);
            let tree = parser
                .parse(&text)
                .ok_or("could not parse conditional declaration structure")?;
            statements::record(&mut result.groups, headers, tree.root_node(), &text, sets);
            if !result.record(tree.root_node(), sets, headers, &mut effects) {
                return Ok(result);
            }
        }
        merge_ranges(&mut result.scopes);
        merge_ranges(&mut effects);
        result.relevant = affected(headers, code.len(), &effects);
        let effects = group_effects(code, headers);
        for (id, group) in result.groups.iter_mut().enumerate() {
            let span = headers[group.tests[0]].range.start..headers[group.end].range.end;
            let (before, after) = (effects[group.tests[0]], effects[group.end]);
            group.changes_environment = before.0 != after.0;
            group.neutral = !group.changes_environment && before.1 == after.1;
            if !crosses(&result.scopes, span) {
                result.gates.push(id);
            }
        }
        result.complete = true;
        Ok(result)
    }

    fn project(&self, code: &str, headers: &[Header], starts: &[usize], view: usize) -> Vec<u8> {
        let mut bytes = code.as_bytes().to_vec();
        let mut choices = Vec::new();
        let mut active = true;
        let mut selection = view;
        let mut end = 0;
        for (i, h) in headers.iter().enumerate() {
            if !active {
                blank(&mut bytes[end..h.range.start]);
            }
            end = h.range.end;
            match h.directive {
                Directive::If(_) => {
                    let group = &self.groups[starts[i]];
                    let (chosen, local) = group.choice(selection);
                    choices.push((active, selection, chosen, 0));
                    selection = local;
                    active = active && chosen == 0;
                }
                Directive::Else | Directive::Elif(_) => {
                    let (parent, _, chosen, arm) = choices.last_mut().unwrap();
                    *arm += 1;
                    active = *parent && *arm == *chosen;
                }
                Directive::End => {
                    let (parent, outer, _, _) = choices.pop().unwrap();
                    active = parent;
                    selection = outer;
                }
                _ => {}
            }
        }
        bytes
    }

    fn record(
        &mut self,
        root: tree_sitter::Node<'_>,
        sets: &LanguageSets,
        headers: &[Header],
        effects: &mut Vec<Range<usize>>,
    ) -> bool {
        let mut pending = vec![root];
        while let Some(node) = pending.pop() {
            let span = node.start_byte()..node.end_byte();
            if sets.function_nodes.contains(node) && crate::functions::is_implemented_function(node)
                || node.kind() == "global_statement"
            {
                self.scopes.push(span.clone());
                effects.push(span);
                continue;
            }
            if node.kind() == "compound_statement"
                && node.parent().is_some_and(|parent| {
                    matches!(parent.kind(), "translation_unit" | "declaration_list")
                })
            {
                return false;
            }
            if let Some(range) = uncertain_or_measured(node, sets, headers) {
                effects.push(range.clone());
                self.scopes.push(range);
            }
            pending.extend(node.named_children(&mut node.walk()));
            if node
                .child_by_field_name("operator")
                .is_some_and(|op| matches!(op.kind(), "&&" | "||" | "and" | "or"))
            {
                effects.push(node.start_byte()..node.end_byte());
            }
        }
        true
    }
}

fn group_effects(code: &str, headers: &[Header]) -> Vec<(usize, usize)> {
    let mut environment = 0;
    let mut content = 0;
    headers
        .iter()
        .enumerate()
        .map(|(i, header)| {
            let before = (environment, content);
            if matches!(
                header.directive,
                Directive::Define(_) | Directive::Undef(_) | Directive::Line(_) | Directive::Error
            ) {
                environment += 1;
            }
            if let Some(next) = headers.get(i + 1) {
                if !code[header.range.end..next.range.start].trim().is_empty() {
                    content += 1;
                }
            }
            before
        })
        .collect()
}

fn uncertain_or_measured(
    node: tree_sitter::Node<'_>,
    sets: &LanguageSets,
    headers: &[Header],
) -> Option<Range<usize>> {
    let node = if node.is_missing() {
        node.parent()?
    } else {
        node
    };
    (node.has_error()
        && (node.is_error()
            || node
                .children(&mut node.walk())
                .any(|child| child.is_missing()))
        || crosses_declaration(node, headers)
        || sets.decision_nodes.contains(node)
        || sets.nesting_nodes.contains(node))
    .then(|| node.start_byte()..node.end_byte())
}

fn crosses_declaration(node: tree_sitter::Node<'_>, headers: &[Header]) -> bool {
    if !matches!(
        node.kind(),
        "declaration" | "field_declaration" | "method_declaration"
    ) {
        return false;
    }
    let next = headers.partition_point(|h| h.range.start <= node.start_byte());
    headers
        .get(next)
        .is_some_and(|h| h.range.end < node.end_byte())
}

impl Group {
    fn choice(&self, selection: usize) -> (usize, usize) {
        let mut local = selection % self.width;
        for (i, arm) in self.arms.iter().enumerate() {
            if local < arm.width {
                return (i, local);
            }
            local -= arm.width;
        }
        unreachable!()
    }
    fn finish(&mut self, end: usize) -> usize {
        self.end = end;
        if self.tests.len() == self.arms.len() {
            self.arms.push(Arm { width: 1 });
        }
        self.width = self.arms.iter().map(|arm| arm.width).sum();
        self.width
    }
    fn new(parent: Option<usize>, opener: usize) -> Self {
        Self {
            parent,
            statements: None,
            neutral: false,
            changes_environment: false,
            splittable: true,
            tests: vec![opener],
            end: opener,
            arms: vec![Arm { width: 1 }],
            width: 0,
        }
    }
}

fn branches(headers: &[Header]) -> (Vec<Group>, Vec<usize>, usize) {
    let mut groups = Vec::<Group>::new();
    let mut open = Vec::new();
    let mut starts = vec![0; headers.len()];
    let mut width = 1;
    for (i, h) in headers.iter().enumerate() {
        match h.directive {
            Directive::If(_) => {
                let id = groups.len();
                starts[i] = id;
                groups.push(Group::new(open.last().copied(), i));
                open.push(id);
            }
            Directive::Elif(_) | Directive::Else => {
                let group = &mut groups[*open.last().unwrap()];
                group.arms.push(Arm { width: 1 });
                if matches!(h.directive, Directive::Elif(_)) {
                    group.tests.push(i);
                }
            }
            Directive::End => {
                let group = &mut groups[open.pop().unwrap()];
                let w = group.finish(i);
                if let Some(&parent) = open.last() {
                    let arm = groups[parent].arms.last_mut().unwrap();
                    arm.width = arm.width.max(w);
                } else {
                    width = width.max(w);
                }
            }
            _ => {}
        }
    }
    (groups, starts, width)
}

fn blank(bytes: &mut [u8]) {
    for byte in bytes {
        if !matches!(*byte, b'\r' | b'\n') {
            *byte = b' ';
        }
    }
}

fn merge_ranges(spans: &mut Vec<Range<usize>>) {
    spans.sort_unstable_by_key(|r| (r.start, r.end));
    let mut merged = Vec::<Range<usize>>::new();
    for r in spans.drain(..) {
        if let Some(last) = merged.last_mut().filter(|last| last.end > r.start) {
            last.end = last.end.max(r.end);
        } else {
            merged.push(r);
        }
    }
    *spans = merged;
}

fn crosses(scopes: &[Range<usize>], span: Range<usize>) -> bool {
    let start = scopes.partition_point(|scope| scope.end <= span.start);
    scopes[start..]
        .iter()
        .take_while(|scope| scope.start < span.end)
        .any(|scope| scope.start < span.start || scope.end > span.end)
}

fn affected(headers: &[Header], end: usize, effects: &[Range<usize>]) -> Vec<bool> {
    let mut flags = vec![false; headers.len()];
    let mut enclosing = Vec::new();
    for (i, h) in headers.iter().enumerate() {
        match h.directive {
            Directive::If(_) => enclosing.push(i),
            Directive::End => {
                enclosing.pop();
            }
            _ => {}
        }
        if let Some(&opener) = enclosing.last() {
            let next = headers.get(i + 1).map_or(end, |h| h.range.start);
            let first = effects.partition_point(|r| r.end <= h.range.end);
            flags[opener] |= effects.get(first).is_some_and(|r| r.start < next);
        }
    }
    flags
}
