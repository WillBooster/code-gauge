//! What the metric pass records of one configuration of a file with conditional directives, so
//! that `conditional` can merge the configurations by original position. Positions are UTF-16
//! byte offsets, which every configuration's text shares with the original file.

use std::ops::Range;

use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::complexity::{
    find_boolean_operator_text, normalize_boolean_operator, PARENTHESIZED_NODE_TYPES,
};
use crate::tree_index::NodeExt;
use crate::util::{all_children, node_text, Source};

/// A node's identity across configurations: where it starts and its kind.
pub type Origin = (usize, u16);

/// A node kind no grammar uses, for the directives of a conditional group.
pub const DIRECTIVE_KIND: u16 = u16::MAX;
/// A node kind no grammar uses, for a conditional group as a block.
pub const GROUP_KIND: u16 = u16::MAX - 1;

#[derive(Default)]
pub struct Recording {
    pub increments: Vec<Increment>,
    pub functions: Vec<FunctionOccurrence>,
    pub sequences: Vec<Sequence>,
    pub blocks: Vec<Block>,
    /// For each token that the scan was given, the nesting of the code that starts there.
    pub levels: Vec<Option<Level>>,
    pub max_nesting: u64,
}

/// The complexity that one node adds.
pub struct Increment {
    pub origin: Origin,
    /// Where the statement of a switch branch starts: two branches that share their origin or this
    /// position in different configurations are one branch.
    pub statement: Option<usize>,
    /// The innermost function whose frame the node is in.
    pub owner: Option<usize>,
    /// Whether the cyclomatic path belongs to the owner's own body rather than to the file.
    pub own_body: bool,
    pub cyclomatic: u64,
    /// Cognitive points that do not depend on nesting.
    pub flat: u64,
    /// How many `1 + nesting` cognitive increments the node adds.
    pub sensitive: u64,
    /// The cognitive nesting of the node, counted from the file.
    pub nesting: u64,
}

impl Increment {
    /// The cognitive complexity the increment adds to a function entered at cognitive nesting
    /// `entry`, or to the file at 0.
    pub fn cognitive(&self, entry: u64) -> u64 {
        self.flat + self.sensitive * (1 + self.nesting.saturating_sub(entry))
    }
}

pub struct FunctionOccurrence {
    pub kind: u16,
    /// How many enclosing functions of the same kind end where this one does.
    pub depth: u32,
    pub anchor: usize,
    pub end: usize,
    /// Where the first statement of its own body starts, which alternative headers and endings
    /// around one body share.
    pub first_statement: Option<usize>,
    /// The function whose frame holds this one.
    pub parent: Option<usize>,
    pub entry_cognitive: u64,
    pub entry_structural: u64,
    pub nesting_depth: u64,
}

/// A sequence of one logical operator, which scores one cognitive point.
pub struct Sequence {
    pub owner: Option<usize>,
    /// The start of its first operator token.
    pub position: usize,
    /// Where each operator token and each of its operands start, tagged with the operator.
    pub parts: Vec<(u8, usize)>,
}

/// A branching construct or nested function that the reported blocks of a function can name.
pub struct Block {
    pub origin: Origin,
    pub span: Range<usize>,
    pub start_line: usize,
    pub end_line: usize,
    pub name: Option<String>,
    pub owner: usize,
}

/// The nesting that the code starting at a token gets from the syntax around it.
#[derive(Clone, Copy)]
pub struct Level {
    pub cognitive: u64,
    pub structural: u64,
    pub owner: Option<usize>,
}

/// How to measure one configuration of a file with conditional directives.
pub struct Scan<'a> {
    /// How many arms of conditional groups that nest like control structures enclose a UTF-16
    /// byte offset, and how many enclose a whole range.
    pub arm_depth: &'a dyn Fn(usize) -> u64,
    pub arms_around: &'a dyn Fn(Range<usize>) -> u64,
    /// The tokens whose nesting `Recording::levels` reports.
    pub tokens: &'a [Range<usize>],
}

pub struct Recorder<'t, 'scan> {
    pub scan: &'scan Scan<'scan>,
    pub recording: Recording,
    /// The nodes being visited, from the root, each with the nesting its parent gives it.
    pub path: Vec<PathEntry<'t>>,
    /// The indices of `scan.tokens` by start, until a node starting there covers them.
    pub waiting: FxHashMap<usize, Vec<usize>>,
    /// The sequence of each binary logical expression visited.
    sequence_of: FxHashMap<usize, usize>,
}

pub struct PathEntry<'t> {
    pub node: Node<'t>,
    pub nesting: u64,
    pub bonus: u64,
}

impl<'t, 'scan> Recorder<'t, 'scan> {
    pub fn new(scan: &'scan Scan<'scan>) -> Self {
        let mut waiting: FxHashMap<usize, Vec<usize>> = FxHashMap::default();
        for (i, token) in scan.tokens.iter().enumerate() {
            waiting.entry(token.start).or_default().push(i);
        }
        Self {
            scan,
            recording: Recording {
                levels: vec![None; scan.tokens.len()],
                ..Recording::default()
            },
            path: Vec::new(),
            waiting,
            sequence_of: FxHashMap::default(),
        }
    }

    /// Records a logical operator token of `binary` in its sequence: the run of binaries of one
    /// operator that `starts_boolean_operator_sequence` counts once.
    pub fn record_operator(
        &mut self,
        token: Node<'t>,
        binary: Node<'t>,
        owner: Option<usize>,
        code: &Source<'_>,
    ) {
        let operator = normalize_boolean_operator(node_text(token, code));
        let tag = u8::from(operator != "&&");
        let mut chain = Vec::new();
        let mut current = binary;
        let sequence = loop {
            if let Some(&sequence) = self.sequence_of.get(&current.id()) {
                break sequence;
            }
            chain.push(current.id());
            let mut ancestor = current.parent_node();
            while let Some(node) =
                ancestor.filter(|n| PARENTHESIZED_NODE_TYPES.contains(&n.kind_name()))
            {
                ancestor = node.parent_node();
            }
            match ancestor {
                Some(outer)
                    if outer.kind_id() == current.kind_id()
                        && find_boolean_operator_text(outer, code)
                            .map(normalize_boolean_operator)
                            == Some(operator) =>
                {
                    current = outer;
                }
                _ => {
                    let sequences = &mut self.recording.sequences;
                    sequences.push(Sequence {
                        owner,
                        position: token.start_byte(),
                        parts: Vec::new(),
                    });
                    break sequences.len() - 1;
                }
            }
        };
        for id in chain {
            self.sequence_of.insert(id, sequence);
        }
        let sequence = &mut self.recording.sequences[sequence];
        sequence.position = sequence.position.min(token.start_byte());
        sequence
            .parts
            .extend(operator_parts(token, binary).map(|at| (tag, at)));
    }
}

/// Where an operator token of `binary` and the operands beside it start, which a sequence
/// shares with the same sequence in another configuration.
fn operator_parts(token: Node<'_>, binary: Node<'_>) -> impl Iterator<Item = usize> {
    let children = all_children(binary);
    let index = children.iter().position(|child| child.id() == token.id());
    let start = |child: Option<&Node<'_>>| child.map(|child| child.start_byte());
    let previous = index.and_then(|i| start(children[..i].iter().rfind(|child| !child.is_extra())));
    let next = index.and_then(|i| start(children[i + 1..].iter().find(|child| !child.is_extra())));
    [Some(token.start_byte()), previous, next]
        .into_iter()
        .flatten()
}

/// The index in `path`, a node's ancestors from the root to the node, of the node whose nesting
/// the code starting at the node has: the node itself, except that an `else` and the branch after
/// one continue their chain, at the level of the chain's first branch.
pub fn level_owner(path: &[PathEntry<'_>]) -> usize {
    let node = path.len() - 1;
    let mut first = if matches!(path[node].node.kind_name(), "else" | "else_clause") {
        node.saturating_sub(1)
    } else if follows_else(path[node].node) {
        node
    } else {
        return node;
    };
    while follows_else(path[first].node) {
        let kind = path[first].node.kind_id();
        let Some(owner) = (0..first).rev().find(|&i| path[i].node.kind_id() == kind) else {
            break;
        };
        first = owner;
    }
    first
}

/// Whether the branch is the `if` of an `else if`: it follows an `else` token and has the kind of
/// the conditional owning that `else`, so a loop used as an unbraced `else` body is not one.
fn follows_else(node: Node<'_>) -> bool {
    let Some(parent) = node.parent_node() else {
        return false;
    };
    let siblings = all_children(parent);
    let Some(index) = siblings
        .iter()
        .position(|sibling| sibling.id() == node.id())
    else {
        return false;
    };
    let Some(token) = siblings[..index]
        .iter()
        .rev()
        .find(|sibling| !sibling.is_extra())
    else {
        return false;
    };
    if token.is_named() || token.kind_name() != "else" {
        return false;
    }
    let owner = if parent.kind_name() == "else_clause" {
        parent.parent_node()
    } else {
        Some(parent)
    };
    owner.is_some_and(|owner| owner.kind_id() == node.kind_id())
}
