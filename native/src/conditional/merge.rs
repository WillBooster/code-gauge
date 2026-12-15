//! Merges the measurements of the configurations of a file by original position: each increment
//! counts once at its largest, for every function that holds it and for the file.

use rustc_hash::FxHashMap;

use crate::recording::{Increment, Origin, Recording};
use crate::types::FunctionMetrics;

/// The measurements of every configuration, merged by original position.
#[derive(Default)]
pub(crate) struct Merged {
    occurrences: Vec<Occurrence>,
    increments: Vec<Increment>,
    sequences: Vec<SequenceItem>,
    /// Functions, joined wherever two share a name position or an end.
    identities: Joined<(u8, u16, u32, usize)>,
    max_nesting: u64,
    global_statements: bool,
}

/// One sequence of logical operators as one configuration shows it.
struct SequenceItem {
    owner: Option<usize>,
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
            self.identities.record([
                (0, kind, depth, occurrence.anchor),
                (1, kind, depth, occurrence.end),
            ]);
            self.occurrences.push(Occurrence {
                metrics: Some(metrics),
                parent: global(occurrence.parent),
                entry_cognitive: occurrence.entry_cognitive,
                nesting_depth: occurrence.nesting_depth,
            });
        }
        for mut increment in recording.increments {
            increment.owner = global(increment.owner);
            self.increments.push(increment);
        }
        for sequence in recording.sequences {
            self.sequences.push(SequenceItem {
                owner: global(sequence.owner),
                parts: sequence.parts,
            });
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
            keep(&mut file_cyclomatic, increment.origin, increment.cyclomatic);
            if let Some(owner) = increment.owner.filter(|_| increment.own_body) {
                keep(
                    &mut cyclomatic,
                    (identity[owner], increment.origin),
                    increment.cyclomatic,
                );
            }
        }
        let (file_sequences, function_sequences) = self.score_sequences(&identity);
        let mut built = self.build(
            physical,
            &identity,
            &cyclomatic,
            &cognitive,
            &function_sequences,
        );
        built.sort_by_key(|f| (f.start_line, f.start_column, f.anchor));
        let file = FileComplexity {
            cyclomatic: built.len() as u64
                + file_cyclomatic.values().sum::<u64>()
                + u64::from(self.global_statements),
            cognitive: file_cognitive.values().sum::<u64>() + file_sequences,
            nesting: self.max_nesting,
        };
        *functions = built;
        file
    }

    /// Counts each joined sequence once for the file and once for each function it is in.
    fn score_sequences(&mut self, identity: &[usize]) -> (u64, FxHashMap<usize, u64>) {
        let items = std::mem::take(&mut self.sequences);
        let mut joined: Joined<(u8, usize)> = Joined::default();
        for item in &items {
            joined.record(item.parts.iter().copied());
        }
        let mut sequences: FxHashMap<usize, Vec<usize>> = FxHashMap::default();
        for (i, item) in items.iter().enumerate() {
            let entry = sequences.entry(joined.root(i)).or_default();
            let owners = std::iter::successors(item.owner, |&i| self.occurrences[i].parent);
            entry.extend(owners.map(|i| identity[i]));
        }
        let count = sequences.len() as u64;
        let mut per_function: FxHashMap<usize, u64> = FxHashMap::default();
        for mut owners in sequences.into_values() {
            owners.sort_unstable();
            owners.dedup();
            for owner in owners {
                *per_function.entry(owner).or_default() += 1;
            }
        }
        (count, per_function)
    }

    fn build(
        &mut self,
        physical: Vec<FunctionMetrics>,
        identity: &[usize],
        cyclomatic: &FxHashMap<(usize, Origin), u64>,
        cognitive: &FxHashMap<(usize, Origin), u64>,
        sequences: &FxHashMap<usize, u64>,
    ) -> Vec<FunctionMetrics> {
        let mut members: FxHashMap<usize, Vec<usize>> = FxHashMap::default();
        for (i, &root) in identity.iter().enumerate() {
            members.entry(root).or_default().push(i);
        }
        let mut own_cyclomatic: FxHashMap<usize, u64> = FxHashMap::default();
        for (&(owner, _), &value) in cyclomatic {
            *own_cyclomatic.entry(owner).or_default() += value;
        }
        let mut own_cognitive: FxHashMap<usize, u64> = FxHashMap::default();
        for (&(owner, _), &value) in cognitive {
            *own_cognitive.entry(owner).or_default() += value;
        }
        let mut physical: Vec<Option<FunctionMetrics>> = physical.into_iter().map(Some).collect();
        let mut built = Vec::with_capacity(members.len());
        let mut roots: Vec<_> = members.into_iter().collect();
        roots.sort_unstable_by_key(|(root, _)| *root);
        for (root, occurrences) in roots {
            let total = own_cognitive.get(&root).copied().unwrap_or(0)
                + sequences.get(&root).copied().unwrap_or(0);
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
            function.cognitive_blocks = Vec::new();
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

/// Keeps the larger of `value` and the value kept for `key`.
fn keep<K: std::hash::Hash + Eq>(map: &mut FxHashMap<K, u64>, key: K, value: u64) {
    if value > 0 {
        let kept = map.entry(key).or_insert(0);
        *kept = (*kept).max(value);
    }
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
