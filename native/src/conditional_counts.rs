use crate::complexity::LanguageSets;
use crate::halstead::visit_halstead_token;
use crate::types::{FunctionMetrics, HalsteadCounts};
use crate::util::Source;
use rustc_hash::{FxHashMap, FxHashSet};
use std::ops::Range;
use tree_sitter::Node;

pub(crate) struct ConditionalCounts<'a> {
    source: &'a Source<'a>,
    guards: FxHashMap<usize, Guard>,
    sections: Vec<Range<usize>>,
    functions: FxHashMap<(usize, Option<String>), Occurrences>,
}

struct Guard {
    group: Range<usize>,
    condition: String,
}

#[derive(Default)]
struct Occurrences {
    declaration: u64,
    clauses: FxHashSet<usize>,
    statements: FxHashMap<(usize, u16), u64>,
    tokens: FxHashMap<usize, (bool, String)>,
    guards: FxHashMap<usize, u8>,
    conditional: bool,
}

impl<'a> ConditionalCounts<'a> {
    pub fn new(source: &'a Source<'a>) -> Option<Self> {
        source.csharp_arms.as_ref()?;
        let mut result = Self {
            source,
            guards: Default::default(),
            sections: Vec::new(),
            functions: Default::default(),
        };
        let mut stack = Vec::<(usize, Vec<(usize, String)>)>::new();
        for (range, word, condition) in source.directives(true) {
            match word.as_str() {
                "if" => stack.push((range.start, vec![(range.start, condition)])),
                "elif" => {
                    if let Some((_, guards)) = stack.last_mut() {
                        guards.push((range.start, condition));
                    }
                }
                "endif" => {
                    if let Some((start, guards)) = stack.pop() {
                        result.finish_group(start..range.end, guards, stack.is_empty());
                    }
                }
                _ => {}
            }
        }
        Some(result)
    }

    fn finish_group(&mut self, group: Range<usize>, guards: Vec<(usize, String)>, outermost: bool) {
        for (at, condition) in guards {
            self.guards.insert(
                at,
                Guard {
                    group: group.clone(),
                    condition,
                },
            );
        }
        if outermost {
            self.sections.push(group);
        }
    }

    pub fn observe(
        &mut self,
        node: Node<'_>,
        function: &FunctionMetrics,
        code: &Source<'_>,
        selections: &[(usize, bool)],
        sets: &LanguageSets,
    ) {
        let span =
            self.source.utf8_offset(node.start_byte())..self.source.utf8_offset(node.end_byte());
        let first = self.sections.partition_point(|r| r.end <= span.start);
        let Some(section) = self.sections.get(first).filter(|r| r.start < span.end) else {
            return;
        };
        let next = self.sections.partition_point(|r| r.start < span.end);
        let entry = self
            .functions
            .entry((function.anchor, function.name.clone()))
            .or_default();
        entry.conditional |=
            section.contains(&span.start) || self.sections[next - 1].end >= span.end;
        entry.record(node, code, sets);
        for &(at, selected) in selections {
            if self
                .guards
                .get(&at)
                .is_some_and(|g| g.group.start >= span.start && g.group.end <= span.end)
            {
                *entry.guards.entry(at).or_default() |= if selected { 1 } else { 2 };
            }
        }
    }

    pub fn apply(mut self, functions: &mut [FunctionMetrics]) {
        let mut guards = FxHashMap::default();
        for f in functions {
            let mut events = self
                .functions
                .remove(&(f.anchor, f.name.clone()))
                .unwrap_or_default();
            for &anchor in &f.alternate_anchors {
                if let Some(other) = self.functions.remove(&(anchor, f.name.clone())) {
                    events.merge(other);
                }
            }
            if !events.conditional {
                continue;
            }
            f.ncss = events.declaration
                + events.statements.values().sum::<u64>()
                + events.clauses.len() as u64;
            let mut totals = TokenCounts::default();
            for (_, (op, text)) in events.tokens {
                totals.add(op, &text);
            }
            for (at, _) in events.guards.drain().filter(|(_, seen)| *seen == 3) {
                let tokens = guards
                    .entry(at)
                    .or_insert_with(|| guard_tokens(&self.guards[&at].condition));
                for (op, text) in tokens {
                    totals.add(*op, text);
                }
            }
            f.halstead_counts = totals.finish();
        }
    }
}

impl Occurrences {
    fn merge(&mut self, other: Self) {
        self.declaration = self.declaration.max(other.declaration);
        self.conditional |= other.conditional;
        self.clauses.extend(other.clauses);
        self.tokens.extend(other.tokens);
        for (key, n) in other.statements {
            let count = self.statements.entry(key).or_default();
            *count = (*count).max(n);
        }
        for (at, state) in other.guards {
            *self.guards.entry(at).or_default() |= state;
        }
    }

    fn record(&mut self, root: Node<'_>, code: &Source<'_>, sets: &LanguageSets) {
        let mut pending = vec![(root, true)];
        while let Some((node, visit_tokens)) = pending.pop() {
            let own = crate::ncss::visit_ncss(
                node,
                node.parent(),
                &sets.ncss_nodes,
                &sets.ncss_containers,
                &sets.ncss_bare_body_parents,
                |alternative| {
                    let keyword =
                        std::iter::successors(alternative.prev_sibling(), |n| n.prev_sibling())
                            .find(|n| !n.is_extra())
                            .filter(|n| n.kind() == "else");
                    self.clauses
                        .insert(keyword.unwrap_or(alternative).start_byte());
                },
            );
            if node == root {
                self.declaration = self.declaration.max(own.max(1));
            } else if own > 0 {
                let count = self
                    .statements
                    .entry((node.start_byte(), node.kind_id()))
                    .or_default();
                *count = (*count).max(own);
            }
            let descend = visit_tokens
                && visit_halstead_token(node, code, |op, text| {
                    self.tokens
                        .entry(node.start_byte())
                        .or_insert_with(|| (op, text.to_owned()));
                });
            pending.extend(
                node.children(&mut node.walk())
                    .filter(|n| descend || n.is_named())
                    .map(|child| (child, descend)),
            );
        }
    }
}

#[derive(Default)]
struct TokenCounts {
    distinct: [FxHashSet<String>; 2],
    total: [u64; 2],
}
impl TokenCounts {
    fn add(&mut self, operator: bool, text: &str) {
        let i = usize::from(operator);
        self.total[i] += 1;
        if !self.distinct[i].contains(text) {
            self.distinct[i].insert(text.to_owned());
        }
    }
    fn finish(self) -> HalsteadCounts {
        HalsteadCounts {
            distinct_operands: self.distinct[0].len(),
            distinct_operators: self.distinct[1].len(),
            total_operands: self.total[0],
            total_operators: self.total[1],
        }
    }
}

fn guard_tokens(condition: &str) -> Vec<(bool, String)> {
    let text = format!("#if {condition}\n#endif\n");
    let code = Source::plain(&text);
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&tree_sitter_c_sharp::LANGUAGE.into())
        .expect("linked C# grammar");
    let tree = parser
        .parse_utf16_le(text.encode_utf16().collect::<Vec<_>>())
        .expect("C# directive parse");
    let mut tokens = Vec::new();
    let mut pending = vec![tree.root_node()];
    while let Some(node) = pending.pop() {
        if visit_halstead_token(node, &code, |op, text| tokens.push((op, text.to_owned()))) {
            pending.extend(node.children(&mut node.walk()));
        }
    }
    tokens
}
