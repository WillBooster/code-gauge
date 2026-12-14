//! Merges the measurements of the configurations of a file by original position: each increment
//! counts once at its largest, for every function that holds it and for the file.

use std::ops::Range;

use rustc_hash::FxHashMap;

use crate::complexity::CognitiveBlockNode;
use crate::recording::{Block, Increment, Origin, Recording, GROUP_KIND};
use crate::types::FunctionMetrics;

/// A node kind no grammar uses, for a sequence of logical operators.
const SEQUENCE_KIND: u16 = u16::MAX - 2;

/// The measurements of every configuration, merged by original position.
#[derive(Default)]
pub(crate) struct Merged {
    occurrences: Vec<Occurrence>,
    increments: Vec<Increment>,
    configuration_starts: Vec<usize>,
    sequences: Vec<SequenceItem>,
    blocks: Vec<Block>,
    /// Functions, joined wherever two share a name position, an end, or a first statement.
    identities: Joined<(u8, u16, u32, usize)>,
    max_nesting: u64,
    global_statements: bool,
}

/// One sequence of logical operators as one configuration shows it.
struct SequenceItem {
    configuration: usize,
    owner: Option<usize>,
    position: usize,
    parts: Vec<(u8, usize)>,
}

/// One function as one configuration shows it.
struct Occurrence {
    metrics: Option<FunctionMetrics>,
    parent: Option<usize>,
    entry_cognitive: u64,
    nesting_depth: u64,
}

/// The file-level complexity that `Merged::finish` gives.
pub(crate) struct FileComplexity {
    pub cyclomatic: u64,
    pub cognitive: u64,
    pub nesting: u64,
}

impl Merged {
    pub(super) fn add(
        &mut self,
        recording: Recording,
        functions: Vec<FunctionMetrics>,
        global_statements: usize,
    ) {
        let base = self.occurrences.len();
        let global = |local: Option<usize>| local.map(|i| base + i);
        debug_assert_eq!(functions.len(), recording.functions.len());
        for (occurrence, metrics) in recording.functions.iter().zip(functions) {
            let (kind, depth) = (occurrence.kind, occurrence.depth);
            let first_statement = occurrence.first_statement.map(|at| (2, kind, depth, at));
            self.identities.record(
                [
                    (0, kind, depth, occurrence.anchor),
                    (1, kind, depth, occurrence.end),
                ]
                .into_iter()
                .chain(first_statement),
            );
            self.occurrences.push(Occurrence {
                metrics: Some(metrics),
                parent: global(occurrence.parent),
                entry_cognitive: occurrence.entry_cognitive,
                nesting_depth: occurrence.nesting_depth,
            });
        }
        let configuration = self.configuration_starts.len();
        self.configuration_starts.push(self.increments.len());
        for mut increment in recording.increments {
            increment.owner = global(increment.owner);
            self.increments.push(increment);
        }
        for sequence in recording.sequences {
            self.sequences.push(SequenceItem {
                configuration,
                owner: global(sequence.owner),
                position: sequence.position,
                parts: sequence.parts,
            });
        }
        for mut block in recording.blocks {
            block.owner += base;
            self.blocks.push(block);
        }
        self.max_nesting = self.max_nesting.max(recording.max_nesting);
        self.global_statements |= global_statements > 0;
    }

    /// The functions of every configuration, each written function once, replacing `functions`,
    /// whose entries describe the physical file and are kept where a configuration shows the same
    /// function.
    pub fn finish(mut self, functions: &mut Vec<FunctionMetrics>) -> FileComplexity {
        let physical = std::mem::take(functions);
        let identity: Vec<usize> = (0..self.occurrences.len())
            .map(|i| self.identities.root(i))
            .collect();
        self.join_switch_branches();
        let chain = |occurrence: Option<usize>| {
            std::iter::successors(occurrence, |&i| self.occurrences[i].parent)
        };
        // The largest increment of each origin, per function and for the file.
        let mut cognitive: FxHashMap<(usize, Origin), u64> = FxHashMap::default();
        let mut cyclomatic: FxHashMap<(usize, Origin), u64> = FxHashMap::default();
        let mut file_cognitive: FxHashMap<Origin, u64> = FxHashMap::default();
        let mut file_cyclomatic: FxHashMap<Origin, u64> = FxHashMap::default();
        for increment in &self.increments {
            for i in chain(increment.owner) {
                let entry = self.occurrences[i].entry_cognitive;
                keep(
                    &mut cognitive,
                    (identity[i], increment.origin),
                    increment.cognitive(entry),
                );
            }
            keep(
                &mut file_cognitive,
                increment.origin,
                increment.cognitive(0),
            );
            match increment.owner.filter(|_| increment.own_body) {
                Some(owner) => keep(
                    &mut cyclomatic,
                    (identity[owner], increment.origin),
                    increment.cyclomatic,
                ),
                None => keep(&mut file_cyclomatic, increment.origin, increment.cyclomatic),
            }
        }
        let file_sequences = self.score_sequences(&identity, &mut cognitive);
        let blocks = self.merge_blocks(&identity);
        let mut built = self.build(physical, &identity, &cyclomatic, &cognitive, blocks);
        built.sort_by_key(|f| (f.start_line, f.start_column, f.anchor));
        let file = FileComplexity {
            cyclomatic: built.iter().map(|f| f.cyclomatic_complexity).sum::<u64>()
                + file_cyclomatic.values().sum::<u64>()
                + u64::from(self.global_statements),
            cognitive: file_cognitive.values().sum::<u64>() + file_sequences,
            nesting: self.max_nesting,
        };
        *functions = built;
        file
    }

    /// Joins the switch branches with one case node, and those sharing a statement that
    /// `join_apart` joins: stacked labels and first statements differ between configurations.
    fn join_switch_branches(&mut self) {
        let mut labels = std::collections::BTreeMap::<usize, (Vec<usize>, Vec<usize>)>::new();
        let starts = &self.configuration_starts;
        for (i, increment) in self.increments.iter().enumerate() {
            if let Some(at) = increment.statement {
                let label = labels.entry(increment.origin.0).or_default();
                label.0.push(starts.partition_point(|&start| start <= i));
                label.1.push(at);
            }
        }
        let label_starts: Vec<usize> = labels.keys().copied().collect();
        let groups = join_apart(labels.into_values());
        let origins: FxHashMap<usize, usize> = label_starts
            .iter()
            .zip(groups)
            .map(|(&label, group)| (label, label_starts[group]))
            .collect();
        for increment in self.increments.iter_mut().filter(|i| i.statement.is_some()) {
            increment.origin.0 = origins[&increment.origin.0];
        }
    }

    /// Scores each joined sequence once for each function it is in, in `cognitive`, and returns
    /// how many sequences the file has.
    fn score_sequences(
        &mut self,
        identity: &[usize],
        cognitive: &mut FxHashMap<(usize, Origin), u64>,
    ) -> u64 {
        let items = std::mem::take(&mut self.sequences);
        let groups = join_apart(
            items
                .iter()
                .map(|item| (vec![item.configuration], item.parts.clone())),
        );
        let mut sequences: FxHashMap<usize, (usize, Vec<usize>)> = FxHashMap::default();
        for (item, group) in items.iter().zip(groups) {
            let entry = sequences
                .entry(group)
                .or_insert((item.position, Vec::new()));
            entry.0 = entry.0.min(item.position);
            let owners = std::iter::successors(item.owner, |&i| self.occurrences[i].parent);
            entry.1.extend(owners.map(|i| identity[i]));
        }
        let count = sequences.len() as u64;
        for (position, mut owners) in sequences.into_values() {
            owners.sort_unstable();
            owners.dedup();
            for owner in owners {
                cognitive.insert((owner, (position, SEQUENCE_KIND)), 1);
            }
        }
        count
    }

    /// The blocks of each function: the branching constructs and nested functions of its own
    /// body and of the functions nested in it, by origin.
    fn merge_blocks(&mut self, identity: &[usize]) -> FxHashMap<usize, FxHashMap<Origin, Block>> {
        let mut merged: FxHashMap<usize, FxHashMap<Origin, Block>> = FxHashMap::default();
        for block in std::mem::take(&mut self.blocks) {
            let owners: Vec<usize> =
                std::iter::successors(Some(block.owner), |&i| self.occurrences[i].parent)
                    .map(|i| identity[i])
                    .collect();
            for owner in owners {
                let kept = merged
                    .entry(owner)
                    .or_default()
                    .entry(block.origin)
                    .or_insert_with(|| Block {
                        origin: block.origin,
                        span: block.span.clone(),
                        start_line: block.start_line,
                        end_line: block.end_line,
                        name: block.name.clone(),
                        owner,
                    });
                kept.span =
                    kept.span.start.min(block.span.start)..kept.span.end.max(block.span.end);
                kept.start_line = kept.start_line.min(block.start_line);
                kept.end_line = kept.end_line.max(block.end_line);
                if kept.name.is_none() {
                    kept.name.clone_from(&block.name);
                }
            }
        }
        merged
    }

    fn build(
        &mut self,
        physical: Vec<FunctionMetrics>,
        identity: &[usize],
        cyclomatic: &FxHashMap<(usize, Origin), u64>,
        cognitive: &FxHashMap<(usize, Origin), u64>,
        mut blocks: FxHashMap<usize, FxHashMap<Origin, Block>>,
    ) -> Vec<FunctionMetrics> {
        let mut members: FxHashMap<usize, Vec<usize>> = FxHashMap::default();
        for (i, &root) in identity.iter().enumerate() {
            members.entry(root).or_default().push(i);
        }
        let mut own_cyclomatic: FxHashMap<usize, u64> = FxHashMap::default();
        for (&(owner, _), &value) in cyclomatic {
            *own_cyclomatic.entry(owner).or_default() += value;
        }
        let mut increments: FxHashMap<usize, Vec<(usize, u64)>> = FxHashMap::default();
        for (&(owner, (position, _)), &value) in cognitive {
            increments.entry(owner).or_default().push((position, value));
        }
        let mut physical: Vec<Option<FunctionMetrics>> = physical.into_iter().map(Some).collect();
        let mut built = Vec::with_capacity(members.len());
        let mut roots: Vec<_> = members.into_iter().collect();
        roots.sort_unstable_by_key(|(root, _)| *root);
        for (root, occurrences) in roots {
            let mut increments = increments.remove(&root).unwrap_or_default();
            increments.sort_unstable();
            let total: u64 = increments.iter().map(|(_, value)| value).sum();
            let reported = blocks
                .remove(&root)
                .map(|blocks| reported_blocks(blocks.into_values().collect(), &increments, total))
                .unwrap_or_default();
            let nesting_depth = (occurrences.iter())
                .map(|&i| self.occurrences[i].nesting_depth)
                .max()
                .unwrap_or(0);
            let shown: Vec<FunctionMetrics> = (occurrences.iter())
                .filter_map(|&i| self.occurrences[i].metrics.take())
                .collect();
            let Some(mut function) = representative(shown, &mut physical) else {
                continue;
            };
            function.cyclomatic_complexity = 1 + own_cyclomatic.get(&root).copied().unwrap_or(0);
            function.cognitive_complexity = total;
            function.cognitive_blocks = reported;
            function.nesting_depth = nesting_depth;
            built.push(function);
        }
        built
    }
}

/// One function from the configurations that show it, spanning all of them: the physical file's
/// entry where it describes one of them, as it measures the code as written, or else the one
/// with the most statements, which shows the most of the code as written, the earliest first.
/// A header that the physical entry shows starts where it does there: a configuration that hides
/// code before it can parse an unexpanded macro there as part of the header.
fn representative(
    mut shown: Vec<FunctionMetrics>,
    physical: &mut [Option<FunctionMetrics>],
) -> Option<FunctionMetrics> {
    shown.sort_by_key(|f| (f.start_line, f.start_column));
    let matched = shown.iter().find_map(|f| {
        physical.iter().position(|p| {
            p.as_ref().is_some_and(|p| {
                (p.anchor, &p.name, p.end_line, p.end_column)
                    == (f.anchor, &f.name, f.end_line, f.end_column)
            })
        })
    });
    let matched = matched.and_then(|i| physical[i].take());
    let start = (shown.iter())
        .filter(|f| matched.as_ref().is_none_or(|p| p.anchor != f.anchor))
        .map(|f| (f.start_line, f.start_column))
        .chain(matched.as_ref().map(|p| (p.start_line, p.start_column)))
        .min()?;
    let end = shown.iter().map(|f| (f.end_line, f.end_column)).max()?;
    let mut anchors: Vec<usize> = shown.iter().map(|f| f.anchor).collect();
    let mut function = match matched {
        Some(p) => p,
        None => {
            let most = (0..shown.len()).rev().max_by_key(|&i| shown[i].ncss)?;
            shown.swap_remove(most)
        }
    };
    (function.start_line, function.start_column) = start;
    (function.end_line, function.end_column) = end;
    anchors.retain(|&a| a != function.anchor);
    anchors.sort_unstable();
    anchors.dedup();
    function.alternate_anchors = anchors;
    Some(function)
}

/// The reported blocks of a function from its merged blocks and its increments, sorted by position.
fn reported_blocks(
    mut blocks: Vec<Block>,
    increments: &[(usize, u64)],
    total: u64,
) -> Vec<crate::types::CognitiveBlock> {
    let mut sums = Vec::with_capacity(increments.len() + 1);
    sums.push(0u64);
    for (_, value) in increments {
        sums.push(sums.last().unwrap() + value);
    }
    let within = |span: &Range<usize>| {
        let from = increments.partition_point(|(position, _)| *position < span.start);
        let to = increments.partition_point(|(position, _)| *position < span.end);
        sums[to] - sums[from]
    };
    remove_crossing_groups(&mut blocks);
    blocks.sort_by_key(|block| (block.span.start, std::cmp::Reverse(block.span.end)));
    // Each block with the blocks directly inside it, built innermost first.
    let mut open: Vec<(Range<usize>, CognitiveBlockNode)> = Vec::new();
    let mut roots = Vec::new();
    let close = |open: &mut Vec<(Range<usize>, CognitiveBlockNode)>,
                 roots: &mut Vec<CognitiveBlockNode>| {
        let (_, node) = open.pop().unwrap();
        if node.cognitive_complexity == 0 {
            return;
        }
        match open.last_mut() {
            Some((_, parent)) => parent.children.push(node),
            None => roots.push(node),
        }
    };
    for block in blocks {
        while open
            .last()
            .is_some_and(|(span, _)| span.end <= block.span.start)
        {
            close(&mut open, &mut roots);
        }
        let node = CognitiveBlockNode {
            cognitive_complexity: within(&block.span),
            name: block.name,
            start_line: block.start_line,
            end_line: block.end_line,
            nesting_sensitive_count: 0,
            children: Vec::new(),
        };
        open.push((block.span, node));
    }
    while !open.is_empty() {
        close(&mut open, &mut roots);
    }
    crate::complexity::select_reported_blocks(&roots, total)
}

/// Leaves out the conditional groups that cross a block, such as one holding only the header of
/// an `if`: syntax blocks nest, and the group's points stay in the blocks around it.
fn remove_crossing_groups(blocks: &mut Vec<Block>) {
    let crosses = |a: &Block, b: &Block| a.span.contains(&b.span.start) && a.span.end < b.span.end;
    let crossing: Vec<bool> = (blocks.iter())
        .map(|g| g.origin.1 == GROUP_KIND && blocks.iter().any(|b| crosses(g, b) || crosses(b, g)))
        .collect();
    let mut crossing = crossing.into_iter();
    blocks.retain(|_| !crossing.next().unwrap_or(false));
}

/// Keeps the larger of `value` and the value kept for `key`.
fn keep<K: std::hash::Hash + Eq>(map: &mut FxHashMap<K, u64>, key: K, value: u64) {
    if value > 0 {
        let kept = map.entry(key).or_insert(0);
        *kept = (*kept).max(value);
    }
}

/// The group of each item, given its configurations and keys: items sharing a key are joined
/// unless the joined group would hold two items of one configuration, which shows them apart.
fn join_apart<K: std::hash::Hash + Eq>(
    items: impl IntoIterator<Item = (Vec<usize>, Vec<K>)>,
) -> Vec<usize> {
    let mut parents: Vec<usize> = Vec::new();
    let mut configurations: Vec<Vec<usize>> = Vec::new();
    let mut holders: FxHashMap<K, Vec<usize>> = FxHashMap::default();
    for (item_configurations, keys) in items {
        let item = parents.len();
        parents.push(item);
        configurations.push(item_configurations);
        for key in keys {
            let holding = holders.entry(key).or_default();
            for &other in holding.iter() {
                let (a, b) = (root(&mut parents, item), root(&mut parents, other));
                if a != b
                    && !configurations[b]
                        .iter()
                        .any(|c| configurations[a].contains(c))
                {
                    let moved = std::mem::take(&mut configurations[b]);
                    configurations[a].extend(moved);
                    parents[b] = a;
                }
            }
            holding.push(item);
        }
    }
    (0..parents.len()).map(|i| root(&mut parents, i)).collect()
}

/// Items of every configuration, each identified by several keys, joined wherever two share a
/// key.
struct Joined<K> {
    /// The item each key belongs to.
    keys: FxHashMap<K, usize>,
    parents: Vec<usize>,
}

impl<K> Default for Joined<K> {
    fn default() -> Self {
        Self {
            keys: FxHashMap::default(),
            parents: Vec::new(),
        }
    }
}

impl<K: std::hash::Hash + Eq> Joined<K> {
    fn record(&mut self, keys: impl IntoIterator<Item = K>) {
        let item = self.parents.len();
        self.parents.push(item);
        for key in keys {
            if let Some(&other) = self.keys.get(&key) {
                let (a, b) = (self.root(item), self.root(other));
                self.parents[a] = b;
            } else {
                self.keys.insert(key, item);
            }
        }
    }

    fn root(&mut self, i: usize) -> usize {
        root(&mut self.parents, i)
    }
}

fn root(parents: &mut [usize], mut i: usize) -> usize {
    while parents[i] != i {
        parents[i] = parents[parents[i]];
        i = parents[i];
    }
    i
}
