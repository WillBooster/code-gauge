use rustc_hash::FxHashMap;
use std::sync::OnceLock;
use tree_sitter::Node;

use crate::languages::LANGUAGES;
pub use crate::recording::Scan;
use crate::recording::{
    level_owner, Block, FunctionOccurrence, Increment, Level, PathEntry, Recorder, Recording,
    ELSE_KIND,
};
use crate::tree_index::{KindSet, NodeExt};
use crate::types::CognitiveBlock;
use crate::util::{all_children, node_text, Source};

// code-gauge-allow-file fileNcss -- the recording of configurations hooks into the one pass that classifies every node, whose frames it reads

/// Node-type lookup sets of a language.
pub struct LanguageSets {
    pub function_nodes: KindSet,
    pub decision_nodes: KindSet,
    pub nesting_nodes: KindSet,
    pub ncss_nodes: KindSet,
    pub ncss_containers: KindSet,
    pub ncss_bare_body_parents: KindSet,
}

impl LanguageSets {
    pub fn of(language: &crate::languages::LanguageDefinition) -> &'static LanguageSets {
        static SETS: [OnceLock<LanguageSets>; LANGUAGES.len()] =
            [const { OnceLock::new() }; LANGUAGES.len()];
        let index = LANGUAGES
            .iter()
            .position(|candidate| candidate.name == language.name)
            .expect("every language is listed in LANGUAGES");
        SETS[index].get_or_init(|| LanguageSets {
            function_nodes: KindSet::new(language.function_node_types),
            decision_nodes: KindSet::new(language.decision_node_types),
            nesting_nodes: KindSet::new(language.nesting_node_types),
            ncss_nodes: KindSet::new(language.ncss_node_types),
            ncss_containers: KindSet::new(language.ncss_container_node_types),
            ncss_bare_body_parents: KindSet::new(language.ncss_bare_body_parent_node_types),
        })
    }
}

const BOOLEAN_OPERATORS: &[&str] = &["&&", "||", "and", "or"];
/// Parents under which `&&`/`||`/`and`/`or` tokens are actual boolean operators.
const BOOLEAN_OPERATOR_PARENT_TYPES: &[&str] = &[
    "binary_expression",
    "binary",
    "boolean_operator",
    // C# pattern combinators (`is > 0 and <= 10`) sequence like `&&`/`||` (SonarC#).
    "and_pattern",
    "or_pattern",
];

/// A Ruby stabby lambda's body block is part of the lambda, not a separate function.
pub fn is_lambda_body_block(node: Node<'_>) -> bool {
    (node.kind_name() == "block" || node.kind_name() == "do_block")
        && node
            .parent_node()
            .is_some_and(|parent| parent.kind_name() == "lambda")
}

/// A function node with a body of its own: bodyless declarations (abstract methods, auto-property
/// accessors, accessor-list properties) open no nesting frame, so members inside them are not
/// charged as nested functions.
pub fn is_function_boundary(node: Node<'_>, function_nodes: &KindSet) -> bool {
    function_nodes.contains(node)
        && !is_lambda_body_block(node)
        && crate::functions::is_implemented_function(node)
}

// Sonar cognitive complexity charges a switch/match once as a whole, not per case label. Only
// named nodes are consulted, so anonymous keyword tokens never match.
static SWITCH_LIKE_KINDS: KindSet = KindSet::new(&[
    "switch_statement",
    "switch_expression",
    "expression_switch_statement",
    "type_switch_statement",
    "select_statement",
    "match_expression",
    "match_statement",
    "when_expression",
    "case",
    "case_match",
]);

// Per-case decision nodes: cyclomatic-only, because the switch itself carries the cognitive cost.
static CASE_CLAUSE_KINDS: KindSet = KindSet::new(&[
    "case_clause",
    "switch_case",
    "switch_block_statement_group",
    "switch_rule",
    "case_statement",
    "expression_case",
    "type_case",
    "communication_case",
    "match_arm",
    "switch_section",
    "switch_expression_arm",
    "when_entry",
    "when",
    "in_clause",
]);

const IF_LIKE_NODE_TYPES: &[&str] = &["if_statement", "if_expression", "if", "unless"];

/// A block with the blocks directly inside it, as recorded while its function's frame is open.
pub(crate) struct CognitiveBlockNode {
    /// The name of the nested function the block is.
    pub name: Option<String>,
    pub start_line: usize,
    pub end_line: usize,
    pub cognitive_complexity: u64,
    /// Count of the subtree's `1 + nesting` increments, for re-basing on hoist like the frame's.
    pub nesting_sensitive_count: u64,
    pub children: Vec<CognitiveBlockNode>,
}

/// A block whose node is being visited: the frame's counters when it opened, and the blocks closed
/// inside it so far.
struct OpenCognitiveBlock {
    node_id: usize,
    cognitive_complexity_before: u64,
    nesting_sensitive_count_before: u64,
    children: Vec<CognitiveBlockNode>,
}

/// How many of a function's blocks are reported, largest first.
const MAX_REPORTED_COGNITIVE_BLOCKS: usize = 3;

/// The blocks that say where a function's complexity lies: its outermost blocks, with a block
/// that merely wraps most of the function replaced by the blocks inside it, since a loop or
/// callback around the whole body says nothing about what to extract. A block is such a wrapper
/// when it holds more than half of the function's complexity and the blocks inside it hold at
/// least three quarters of its own. A named nested function is never replaced: its name is what
/// the reader acts on, and the enclosing function's violation is the only one reporting it.
pub(crate) fn select_reported_blocks(
    blocks: &[CognitiveBlockNode],
    total: u64,
) -> Vec<CognitiveBlock> {
    let mut selected: Vec<&CognitiveBlockNode> = blocks.iter().collect();
    while let Some(index) =
        (0..selected.len()).max_by_key(|&index| selected[index].cognitive_complexity)
    {
        let largest = selected[index];
        let inner: u64 = largest
            .children
            .iter()
            .map(|child| child.cognitive_complexity)
            .sum();
        if largest.name.is_some()
            || largest.cognitive_complexity * 2 <= total
            || inner * 4 < largest.cognitive_complexity * 3
        {
            break;
        }
        // In place, so that `selected` stays in source order for the stable sort below.
        selected.splice(index..=index, largest.children.iter());
    }
    selected.sort_by_key(|block| std::cmp::Reverse(block.cognitive_complexity));
    selected
        .into_iter()
        .take(MAX_REPORTED_COGNITIVE_BLOCKS)
        .map(|block| CognitiveBlock {
            name: block.name.clone(),
            start_line: block.start_line,
            end_line: block.end_line,
            cognitive_complexity: block.cognitive_complexity,
        })
        .collect()
}

/// Charges the blocks of a function hoisted `nesting_offset` levels deeper into its parent.
fn rebase_blocks(blocks: &mut [CognitiveBlockNode], nesting_offset: u64) {
    for block in blocks {
        block.cognitive_complexity += block.nesting_sensitive_count * nesting_offset;
        rebase_blocks(&mut block.children, nesting_offset);
    }
}

pub struct FunctionBodyMetrics {
    pub cyclomatic_complexity: u64,
    pub cognitive_complexity: u64,
    pub cognitive_blocks: Vec<CognitiveBlock>,
    pub nesting_depth: u64,
    pub ncss: u64,
}

/// Accumulator for one function body during measure_function_body_metrics' post-order pass.
struct FunctionBodyFrame {
    cyclomatic_complexity: u64,
    cognitive_complexity: u64,
    /// Count of `1 + nesting` cognitive increments, for re-basing on hoist into the parent frame.
    nesting_sensitive_count: u64,
    nesting_depth: u64,
    ncss: u64,
    has_own_ncss_contribution: bool,
    /// Cognitive nesting (structural nesting + function/class bonuses) carried into this body.
    entry_cognitive_nesting: u64,
    /// Structural nesting carried into this body (bonuses excluded), for nesting depth.
    entry_structural_nesting: u64,
    cognitive_blocks: Vec<CognitiveBlockNode>,
    open_cognitive_blocks: Vec<OpenCognitiveBlock>,
    /// The frame's function in the recording, if the pass records.
    occurrence: Option<usize>,
}

impl FunctionBodyFrame {
    fn new(entry_cognitive_nesting: u64, entry_structural_nesting: u64) -> Self {
        FunctionBodyFrame {
            occurrence: None,
            cyclomatic_complexity: 1,
            cognitive_complexity: 0,
            nesting_sensitive_count: 0,
            nesting_depth: 0,
            ncss: 0,
            has_own_ncss_contribution: false,
            entry_cognitive_nesting,
            entry_structural_nesting,
            cognitive_blocks: Vec::new(),
            open_cognitive_blocks: Vec::new(),
        }
    }
}

struct FunctionBodyPass<'sets, 'code, 'source, 't, 'scan> {
    sets: &'sets LanguageSets,
    code: &'code Source<'source>,
    frames: Vec<FunctionBodyFrame>,
    results: FxHashMap<usize, FunctionBodyMetrics>,
    /// Cyclomatic decisions inside class bodies nested in functions, which no function owns.
    nested_class_decisions: u64,
    /// Deepest structural nesting anywhere in the file.
    max_nesting: u64,
    recorder: Option<Box<Recorder<'t, 'scan>>>,
}

/// Per-function body metrics, plus the file-level totals and the cyclomatic decisions no function
/// body owns.
pub struct BodyMetrics {
    pub by_function: FxHashMap<usize, FunctionBodyMetrics>,
    /// Cyclomatic decisions outside every function body (top-level statements, field initializers,
    /// including those of classes nested in functions).
    pub top_level_decisions: u64,
    /// File-level cognitive complexity: nested function/lambda content is charged one nesting
    /// level deeper per function boundary crossed (Sonar spec).
    pub cognitive_complexity: u64,
    pub nesting_depth: u64,
    pub ncss: u64,
    pub recording: Option<Recording>,
}

/// Per-function complexity and NCSS for every function boundary, in one post-order pass so each
/// node is visited once instead of once per enclosing function (issue #35). A function's metrics
/// are its own-body contributions plus, per directly nested function, that function's
/// already-computed totals: NCSS hoists as-is; cognitive complexity re-bases the nested function's
/// nesting-sensitive increments (each worth `1 + nesting`) by the nesting offset at the embedding
/// site, while flat increments (else branches, boolean-operator sequences, chain continuations,
/// jumps, guards) hoist unchanged; cyclomatic complexity and nesting depth describe the own body
/// only, so nothing hoists.
pub fn measure_function_body_metrics<'t>(
    root: Node<'t>,
    sets: &LanguageSets,
    code: &Source<'_>,
    scan: Option<&Scan<'_>>,
) -> BodyMetrics {
    let mut pass = FunctionBodyPass {
        sets,
        code,
        // frames[0] is a sentinel for top-level code, which ends up holding the file's totals.
        frames: vec![FunctionBodyFrame::new(0, 0)],
        results: FxHashMap::default(),
        nested_class_decisions: 0,
        max_nesting: 0,
        recorder: scan.map(|scan| Box::new(Recorder::new(scan))),
    };
    pass.visit(root, 0, 0, false, false, false);
    let recording = pass.recorder.take().map(|recorder| {
        let mut recording = recorder.recording;
        recording.max_nesting = pass.max_nesting;
        recording
    });
    // Every closed frame hoists into its parent, so the sentinel's cognitive increments are re-based
    // to absolute nesting (its entry nesting is 0).
    let file_frame = &pass.frames[0];
    BodyMetrics {
        top_level_decisions: file_frame.cyclomatic_complexity - 1 + pass.nested_class_decisions,
        cognitive_complexity: file_frame.cognitive_complexity,
        nesting_depth: pass.max_nesting,
        ncss: file_frame.ncss,
        by_function: pass.results,
        recording,
    }
}

impl<'t> FunctionBodyPass<'_, '_, '_, 't, '_> {
    fn visit(
        &mut self,
        current: Node<'t>,
        current_nesting: u64,
        mut function_nesting_bonus: u64,
        mut inside_function: bool,
        mut inside_nested_region: bool,
        inside_charged_class_body: bool,
    ) {
        // A class body nested in a function (anonymous/local classes) raises the cognitive nesting
        // level once for everything inside it — PMD charges the class body, not the methods it
        // holds, so methods directly inside a charged class body skip the function-boundary bonus.
        let parent = current.parent_node();
        // A node nests as deep as the syntax around it plus the conditional arms around its start,
        // so a block opened in an arm does not carry that arm's level to code after the `#endif`.
        let arms = self.enter(current, current_nesting, function_nesting_bonus);
        let current_nesting = current_nesting + arms;
        let is_charged_class_body = current.kind_name() == "class_body" && inside_function;
        if is_charged_class_body {
            inside_nested_region = true;
            function_nesting_bonus += 1;
        }
        let opens_frame = is_function_boundary(current, &self.sets.function_nodes);
        if opens_frame {
            if inside_function && !inside_charged_class_body {
                function_nesting_bonus += 1;
            }
            inside_function = true;
        }
        // The node's own increments target the frame it is embedded in, not the one it opens; a
        // frame-opening or charged-class-body node contributes nothing to that frame's own body
        // (cyclomatic/nesting), matching the per-function traversal this pass replaces.
        let entry_cognitive_nesting = self.top_frame().entry_cognitive_nesting;
        let entry_structural_nesting = self.top_frame().entry_structural_nesting;
        let relative_nesting = current_nesting + function_nesting_bonus - entry_cognitive_nesting;
        let counts_for_own_body = !inside_nested_region && !opens_frame;

        let is_decision = self.is_decision(current);
        let is_case_clause = current.is_named() && CASE_CLAUSE_KINDS.contains(current);
        // Ruby's `case ... else` arm is an `else` node; like every other language's default branch
        // it nests its contents inside the switch (it cannot go in the Ruby nesting set because
        // `if`/`begin` else branches would then double-nest under their already-nesting parent).
        let is_nesting = current.is_named()
            && (self.sets.nesting_nodes.contains(current)
                || (current.kind_name() == "else" && is_case_else_parent(parent)));
        // `elsif`/`elif`/`else if` continue a flat chain: they add a decision without a nesting
        // surcharge (Sonar cognitive-complexity semantics).
        let is_continuation = is_decision && is_flat_chain_continuation(current, parent);
        let is_boolean_operator = is_boolean_operator(current, parent, self.code);
        let is_pattern_guard = is_pattern_guard(current, parent);

        let is_switch_like = current.is_named() && SWITCH_LIKE_KINDS.contains(current);
        // Opened before the node's own increments so that the block includes them. The sentinel
        // frame's blocks would be those of top-level code, which no function reports.
        if self.frames.len() > 1
            && (opens_frame || is_switch_like || (is_nesting && !is_continuation))
        {
            self.open_cognitive_block(current);
        }

        // Each branch, short-circuit operator, and pattern guard adds one path (McCabe; NIST SP
        // 500-235 §4); `else` adds none.
        if is_decision || is_boolean_operator || is_pattern_guard {
            if counts_for_own_body {
                self.top_frame().cyclomatic_complexity += 1;
            } else if !opens_frame {
                self.nested_class_decisions += 1;
            }
        }
        if is_decision && !is_case_clause {
            if is_continuation {
                self.top_frame().cognitive_complexity += 1;
            } else {
                self.top_frame().cognitive_complexity += 1 + relative_nesting;
                self.top_frame().nesting_sensitive_count += 1;
            }
        }
        if is_switch_like {
            self.top_frame().cognitive_complexity += 1 + relative_nesting;
            self.top_frame().nesting_sensitive_count += 1;
        }
        // A plain `else` branch adds one flat cognitive point; `else if` chains are charged on the
        // nested if instead.
        self.top_frame().cognitive_complexity += count_plain_else_branches(current, parent);
        // Sonar charges flow-breaking jumps: goto and labeled break/continue add one flat point.
        if is_flow_breaking_jump(current) {
            self.top_frame().cognitive_complexity += 1;
        }

        // A sequence of identical boolean operators reads as one condition, so only the operator
        // starting a sequence adds a cognitive point (Sonar spec).
        if is_boolean_operator && starts_boolean_operator_sequence(parent, self.code, current) {
            self.top_frame().cognitive_complexity += 1;
        }

        // Pattern guards add one independent execution path without nesting.
        if is_pattern_guard {
            self.top_frame().cognitive_complexity += 1;
        }
        let child_nesting = if is_nesting && !is_continuation {
            current_nesting + 1
        } else {
            current_nesting
        };
        self.max_nesting = self.max_nesting.max(child_nesting);
        if counts_for_own_body {
            let frame = self.top_frame();
            frame.nesting_depth = frame
                .nesting_depth
                .max(child_nesting - entry_structural_nesting);
        }

        if opens_frame {
            // A function is inside the arms around all of it, not those around only its header.
            self.open_frame(current, child_nesting - arms, function_nesting_bonus);
        }
        // The node's NCSS contribution belongs to the innermost frame whose subtree holds it — the
        // frame the node opens, if any (per-function NCSS includes the declaration node itself).
        let own_ncss = crate::ncss::ncss_contribution(
            current,
            parent,
            &self.sets.ncss_nodes,
            &self.sets.ncss_containers,
            &self.sets.ncss_bare_body_parents,
        );
        let ncss_frame = self.top_frame();
        ncss_frame.ncss += own_ncss;
        if opens_frame && own_ncss > 0 {
            ncss_frame.has_own_ncss_contribution = true;
        }

        let scored = u8::from(is_decision)
            | u8::from(is_boolean_operator) << 1
            | u8::from(is_pattern_guard) << 2
            | u8::from(counts_for_own_body) << 3
            | u8::from(opens_frame) << 4;
        // Kotlin accessors hang off their property, yet are members of the class body.
        let is_charged_property =
            inside_charged_class_body && current.kind_name() == "property_declaration";
        for child in all_children(current) {
            self.visit(
                child,
                // Children start outside the arms around this node's start; `visit` adds the arms
                // around theirs.
                child_nesting - arms,
                function_nesting_bonus,
                inside_function,
                if opens_frame {
                    false
                } else {
                    inside_nested_region
                },
                is_charged_class_body
                    || (is_charged_property && matches!(child.kind_name(), "getter" | "setter")),
            );
        }

        if opens_frame {
            self.close_frame(current);
        }
        self.close_cognitive_block(current);
        self.leave(current, scored, current_nesting + function_nesting_bonus);
    }

    // The bookkeeping below is kept out of the recursive visit, whose frame size bounds the depth
    // the Workers runtime's stack can measure.

    #[inline(never)]
    fn close_frame(&mut self, node: Node<'_>) {
        let mut closed = self.frames.pop().expect("frame opened above");
        if let (Some(recorder), Some(occurrence)) = (&mut self.recorder, closed.occurrence) {
            recorder.recording.functions[occurrence].nesting_depth = closed.nesting_depth;
        }
        self.results.insert(
            node.id(),
            FunctionBodyMetrics {
                cyclomatic_complexity: closed.cyclomatic_complexity,
                cognitive_complexity: closed.cognitive_complexity,
                cognitive_blocks: select_reported_blocks(
                    &closed.cognitive_blocks,
                    closed.cognitive_complexity,
                ),
                nesting_depth: closed.nesting_depth,
                // A function node without a countable declaration of its own (arrow functions,
                // lambdas, blocks) still counts 1 for the declaration itself.
                ncss: closed.ncss + u64::from(!closed.has_own_ncss_contribution),
            },
        );
        let parent = self.top_frame();
        let nesting_offset = closed.entry_cognitive_nesting - parent.entry_cognitive_nesting;
        parent.cognitive_complexity +=
            closed.cognitive_complexity + closed.nesting_sensitive_count * nesting_offset;
        // The function's block is open in the parent, which is the sentinel for a top-level
        // function: no function reports the sentinel's blocks.
        if let Some(function_block) = parent.open_cognitive_blocks.last_mut() {
            rebase_blocks(&mut closed.cognitive_blocks, nesting_offset);
            function_block.children = closed.cognitive_blocks;
        }
        parent.nesting_sensitive_count += closed.nesting_sensitive_count;
        parent.ncss += closed.ncss;
    }

    #[inline(never)]
    fn open_cognitive_block(&mut self, node: Node<'_>) {
        // The merge rebuilds every block tree of a recorded scan from the recorded blocks.
        if self.recorder.is_some() {
            self.record_block(node);
            return;
        }
        let frame = self.top_frame();
        let open = OpenCognitiveBlock {
            node_id: node.id(),
            cognitive_complexity_before: frame.cognitive_complexity,
            nesting_sensitive_count_before: frame.nesting_sensitive_count,
            children: Vec::new(),
        };
        frame.open_cognitive_blocks.push(open);
    }

    /// Closes the block `node` opened, if any, in the top frame, which is the frame embedding the
    /// node again once a frame the node opened has been hoisted.
    #[inline(never)]
    fn close_cognitive_block(&mut self, node: Node<'_>) {
        let frame = self.top_frame();
        if frame
            .open_cognitive_blocks
            .last()
            .is_none_or(|open| open.node_id != node.id())
        {
            return;
        }
        let open = frame.open_cognitive_blocks.pop().expect("checked above");
        let cognitive_complexity = frame.cognitive_complexity - open.cognitive_complexity_before;
        if cognitive_complexity == 0 {
            return;
        }
        let name = is_function_boundary(node, &self.sets.function_nodes)
            .then(|| crate::functions::find_function_name(node, self.code))
            .flatten();
        let frame = self.top_frame();
        let block = CognitiveBlockNode {
            name,
            start_line: node.start_position().row + 1,
            end_line: node.end_position().row + 1,
            cognitive_complexity,
            nesting_sensitive_count: frame.nesting_sensitive_count
                - open.nesting_sensitive_count_before,
            children: open.children,
        };
        match frame.open_cognitive_blocks.last_mut() {
            Some(enclosing) => enclosing.children.push(block),
            None => frame.cognitive_blocks.push(block),
        }
    }

    fn is_decision(&self, node: Node<'_>) -> bool {
        // Anonymous keyword tokens can share a type with named nodes (Ruby's `if` node contains an
        // `if` keyword token), so only named nodes count as decisions.
        node.is_named()
            && (self.sets.decision_nodes.contains(node) || crate::util::is_else_if_clause(node))
            && !is_pathless_switch_branch(node)
    }

    fn top_frame(&mut self) -> &mut FunctionBodyFrame {
        self.frames
            .last_mut()
            .expect("sentinel frame always present")
    }

    #[inline(never)]
    fn open_frame(&mut self, node: Node<'t>, nesting: u64, bonus: u64) {
        let nesting = nesting
            + self
                .recorder
                .as_ref()
                .map_or(0, |r| (r.scan.arms_around)(node.byte_range()));
        self.frames
            .push(FunctionBodyFrame::new(nesting + bonus, nesting));
        if self.recorder.is_some() {
            self.record_function(node);
        }
    }

    /// Enters `node`, which gets the syntactic nesting `nesting` and the function bonus `bonus`
    /// from its parent, records the level of each token that it is the outermost node at, and
    /// returns how many arms of conditional groups enclose its start.
    #[inline(never)]
    fn enter(&mut self, node: Node<'t>, nesting: u64, bonus: u64) -> u64 {
        let owner = self.top_frame().occurrence;
        let Some(recorder) = self.recorder.as_mut() else {
            return 0;
        };
        recorder.path.push(PathEntry {
            node,
            nesting,
            bonus,
        });
        let arms = (recorder.scan.arm_depth)(node.start_byte());
        let Some(indices) = recorder.waiting.get_mut(&node.start_byte()) else {
            return arms;
        };
        let tokens = recorder.scan.tokens;
        let mut covered = Vec::new();
        // The first node visited that starts at a token and covers it is the outermost.
        indices.retain(|&i| {
            let waits = node.end_byte() < tokens[i].end;
            if !waits {
                covered.push(i);
            }
            waits
        });
        if !covered.is_empty() {
            let first = &recorder.path[level_owner(&recorder.path)];
            let level = Level {
                cognitive: first.nesting + first.bonus,
                structural: first.nesting,
                owner,
            };
            for i in covered {
                recorder.recording.levels[i] = Some(level);
            }
        }
        arms
    }

    /// Leaves `node` and records what it scores, from the bits of `scored` that `visit` packs.
    /// Recording here, after the children, with the classification packed in one byte, keeps the
    /// frame of the recursive `visit`, which bounds the depth of the trees it can measure, as
    /// small as without recording; recording at the classification grew it.
    #[inline(never)]
    fn leave(&mut self, node: Node<'t>, scored: u8, nesting: u64) {
        let Some(recorder) = self.recorder.as_mut() else {
            return;
        };
        recorder.path.pop();
        self.record_increment(node, scored, nesting);
    }

    fn record_increment(&mut self, node: Node<'t>, scored: u8, nesting: u64) {
        let parent = node.parent_node();
        let [is_decision, is_boolean_operator, is_pattern_guard, counts_for_own_body, opens_frame] =
            [0, 1, 2, 3, 4].map(|bit| scored >> bit & 1 != 0);
        let owner = self.top_frame().occurrence;
        let flat = u64::from(is_flow_breaking_jump(node)) + u64::from(is_pattern_guard);
        let continues = is_flat_chain_continuation(node, parent);
        let branches = is_decision && !(node.is_named() && CASE_CLAUSE_KINDS.contains(node));
        let else_points =
            count_plain_else_branches(node, parent) + u64::from(branches && continues);
        let sensitive = u64::from(node.is_named() && SWITCH_LIKE_KINDS.contains(node))
            + u64::from(branches && !continues);
        let path = is_decision || is_boolean_operator || is_pattern_guard;
        let cyclomatic = u64::from(path && (counts_for_own_body || !opens_frame));
        let recorder = self.recorder.as_mut().expect("recording");
        if is_boolean_operator {
            if let Some(binary) = parent {
                recorder.record_operator(node, binary, owner, self.code);
            }
        }
        let increments = &mut recorder.recording.increments;
        if else_points > 0 {
            let holder = parent.filter(|_| continues).unwrap_or(node);
            increments.push(Increment {
                origin: (else_keyword_start(holder), ELSE_KIND),
                statement: None,
                owner,
                own_body: counts_for_own_body,
                cyclomatic: 0,
                flat: else_points,
                sensitive: 0,
                nesting,
            });
        }
        if cyclomatic == 0 && flat == 0 && sensitive == 0 {
            return;
        }
        increments.push(Increment {
            origin: (node.start_byte(), node.kind_id()),
            statement: case_statement(node).map(|statement| statement.start_byte()),
            owner,
            own_body: counts_for_own_body,
            cyclomatic,
            flat,
            sensitive,
            nesting,
        });
    }

    #[inline(never)]
    fn record_function(&mut self, node: Node<'_>) {
        let parent = self.frames[self.frames.len() - 2].occurrence;
        let frame = self.top_frame();
        let (entry_cognitive, entry_structural) = (
            frame.entry_cognitive_nesting,
            frame.entry_structural_nesting,
        );
        let same_end = |ancestor: &Node<'_>| ancestor.end_byte() == node.end_byte();
        let depth = std::iter::successors(node.parent_node(), |n| n.parent_node())
            .take_while(same_end)
            .filter(|ancestor| ancestor.kind_id() == node.kind_id())
            .count();
        let recorder = self.recorder.as_mut().expect("recording");
        let functions = &mut recorder.recording.functions;
        functions.push(FunctionOccurrence {
            kind: node.kind_id(),
            depth: u32::try_from(depth).unwrap_or(u32::MAX),
            anchor: crate::functions::function_anchor(node),
            end: node.end_byte(),
            first_statement: crate::measure::function_body(node)
                .map(|body| body.child_by_field_name("body").unwrap_or(body))
                .and_then(|body| non_comment_children(body).first().map(Node::start_byte)),
            parent,
            entry_cognitive,
            entry_structural,
            nesting_depth: 0,
        });
        let occurrence = functions.len() - 1;
        self.top_frame().occurrence = Some(occurrence);
    }

    #[inline(never)]
    fn record_block(&mut self, node: Node<'_>) {
        let Some(owner) = self.top_frame().occurrence else {
            return;
        };
        let name = is_function_boundary(node, &self.sets.function_nodes)
            .then(|| crate::functions::find_function_name(node, self.code))
            .flatten();
        let recorder = self.recorder.as_mut().expect("recording");
        recorder.recording.blocks.push(Block {
            origin: (node.start_byte(), node.kind_id()),
            span: node.start_byte()..node.end_byte(),
            start_line: node.start_position().row + 1,
            end_line: node.end_position().row + 1,
            name,
            owner,
        });
    }
}

/// Plain else branches attached to `current`: an `else_clause`/Ruby `else`
/// whose branch is not an `else if` continuation, or a bare Java/Go/Kotlin `alternative:` branch
/// without a clause wrapper.
// Inlined into the recursive visit, its child scans enlarge every frame enough to cut the depth the
// Workers runtime's stack can measure by ~10%.
#[inline(never)]
fn count_plain_else_branches(current: Node<'_>, parent: Option<Node<'_>>) -> u64 {
    if !current.is_named() {
        return 0;
    }
    let kind = current.kind_name();
    if kind == "else" {
        // A Ruby `case ... else` is the default arm of a switch, which already counts as a whole
        // (sonar-ruby models it as a match case, not an else branch); `if`/`unless`/`begin` else
        // branches count one point each.
        return u64::from(!is_case_else_parent(parent));
    }
    if kind == "else_clause" {
        if crate::util::is_else_if_clause(current) {
            return 0;
        }
        let has_if_like_child = crate::util::named_children(current)
            .into_iter()
            .map(unwrap_attributed_statement)
            .any(|child| IF_LIKE_NODE_TYPES.contains(&child.kind_name()));
        return if has_if_like_child { 0 } else { 1 };
    }
    if kind != "if_statement" && kind != "if_expression" {
        return 0;
    }
    // Extras (comments) inherit the preceding sibling's field in find_children_by_field_name, so a
    // comment between an `elif_clause` and `else_clause` must not be miscounted as a bare branch.
    crate::util::find_children_by_field_name(current, "alternative")
        .iter()
        .filter(|child| {
            !child.is_extra()
                && child.kind_name() != "else_clause"
                && child.kind_name() != "elif_clause"
                && !IF_LIKE_NODE_TYPES.contains(&child.kind_name())
        })
        .count() as u64
}

/// goto, and break/continue that jump to a label.
// Inlined into the recursive visit, its field lookup enlarges every frame enough to cut the depth the
// Workers runtime's stack can measure by ~5%.
#[inline(never)]
fn is_flow_breaking_jump(node: Node<'_>) -> bool {
    if !node.is_named() {
        return false;
    }
    if node.kind_name() == "goto_statement" {
        return true;
    }
    // Rust and Kotlin jumps are expressions; a Rust `break value` carries a named expression child,
    // so only an explicit Rust `label` child or Kotlin `label` field marks a labeled jump.
    if node.kind_name() == "break_expression" || node.kind_name() == "continue_expression" {
        return node.child_by_field_name("label").is_some()
            || crate::util::named_children(node)
                .iter()
                .any(|child| child.kind_name() == "label" || child.kind_name() == "loop_label");
    }
    // Comments are named children too (`break /* done */;`), so only non-comment children mark a
    // label.
    (node.kind_name() == "break_statement" || node.kind_name() == "continue_statement")
        && crate::util::named_children(node)
            .iter()
            .any(|child| !crate::ncss::COMMENT_NODE_TYPES.contains(&child.kind_name()))
}

/// Wrappers that are transparent when locating the enclosing boolean operation: PMD/Sonar keep a
/// sequence continuous across parentheses (`a && (b && c)` costs one point).
const PARENTHESIZED_NODE_TYPES: &[&str] = &[
    "parenthesized_expression",
    "parenthesized_statements",
    "parenthesized_pattern",
];

/// Whether this boolean operator token starts a new sequence, i.e. its binary node is the root of a
/// run of same-operator binaries (possibly through parentheses). Only the root operator counts one
/// cognitive point: `a && b && c` and `a && (b && c)` cost one, `a && b || c` costs two, matching
/// the Sonar specification and PMD 7.26.0.
fn starts_boolean_operator_sequence(
    binary: Option<Node<'_>>,
    code: &Source<'_>,
    token: Node<'_>,
) -> bool {
    let operator = normalize_boolean_operator(node_text(token, code));
    binary.is_none_or(|binary| enclosing_sequence_binary(binary, operator, code).is_none())
}

/// The binary, through parentheses, that continues the sequence of `operator` that `binary` is in.
pub(crate) fn enclosing_sequence_binary<'t>(
    binary: Node<'t>,
    operator: &str,
    code: &Source<'_>,
) -> Option<Node<'t>> {
    let mut ancestor = binary.parent_node();
    while let Some(node) = ancestor.filter(|n| PARENTHESIZED_NODE_TYPES.contains(&n.kind_name())) {
        ancestor = node.parent_node();
    }
    ancestor.filter(|outer| {
        outer.kind_name() == binary.kind_name()
            && find_boolean_operator_text(*outer, code).map(normalize_boolean_operator)
                == Some(operator)
    })
}

/// C++ `and`/`or` are alternative spellings of `&&`/`||`, so mixing them keeps one sequence.
pub(crate) fn normalize_boolean_operator(text: &str) -> &str {
    match text {
        "and" => "&&",
        "or" => "||",
        _ => text,
    }
}

fn find_boolean_operator_text<'a>(binary_node: Node<'_>, code: &'a Source<'_>) -> Option<&'a str> {
    if let Some(operator) = binary_node.child_by_field_name("operator") {
        return Some(node_text(operator, code));
    }
    all_children(binary_node)
        .into_iter()
        .find(|child| !child.is_named() && BOOLEAN_OPERATORS.contains(&node_text(*child, code)))
        .map(|child| node_text(child, code))
}

/// Java `guard`, C# `when_clause`, Ruby `if_guard`, a Python `case` guard (an `if_clause` under a
/// `case_clause`), a Kotlin guard (the `guard` field of a `when_entry`), and Rust guards inside
/// `match_pattern`. A Python comprehension filter shares
/// the `if_clause` type but is a per-element predicate of one expression, not an extra execution
/// path: Sonar ports differ on it (complexipy charges it), and code-gauge does not, unlike
/// ternaries and conditions, which are charged. A C# exception filter (`catch (E e) when (...)`, a `catch_filter_clause`) is
/// deliberately not charged: the catch itself already counts, and the filter is part of the same
/// handler condition rather than an extra path (SonarC# does not charge it either).
fn is_pattern_guard(node: Node<'_>, parent: Option<Node<'_>>) -> bool {
    if !node.is_named() {
        return false;
    }
    let kind = node.kind_name();
    if kind == "guard" || kind == "when_clause" || kind == "if_guard" || kind == "unless_guard" {
        return true;
    }
    if kind == "if_clause" {
        return parent.is_some_and(|parent| parent.kind_name() == "case_clause");
    }
    if parent.is_some_and(|parent| {
        parent.kind_name() == "when_entry"
            && parent
                .child_by_field_name("guard")
                .is_some_and(|guard| guard.id() == node.id())
    }) {
        return true;
    }
    kind == "match_pattern"
        && all_children(node)
            .iter()
            .any(|child| !child.is_named() && child.kind_name() == "if")
}

/// Ruby `elsif`, Python `elif`, Rust `else if` clauses, and `else if` (an if node in an
/// else/alternative position).
// Inlined into the recursive visit, its child scans enlarge every frame enough to cut the depth the
// Workers runtime's stack can measure by ~10%.
#[inline(never)]
fn is_flat_chain_continuation(node: Node<'_>, parent: Option<Node<'_>>) -> bool {
    let kind = node.kind_name();
    if kind == "elsif" || kind == "elif_clause" || crate::util::is_else_if_clause(node) {
        return true;
    }
    if kind != "if_statement" && kind != "if_expression" && kind != "if" {
        return false;
    }
    let Some(mut parent) = parent else {
        return false;
    };
    // C++ `else [[likely]] if` wraps the if in an attributed statement inside the else clause.
    if parent.kind_name() == "attributed_statement" {
        let Some(grandparent) = parent.parent_node() else {
            return false;
        };
        if grandparent.kind_name() != "else_clause" {
            return false;
        }
        parent = grandparent;
    }
    // JS/C/C++/C# wrap `else if` in an else clause; Java/Go/Kotlin put it directly in
    // `alternative`. An if inside a Rust else-if clause is its condition, not a continuation.
    (parent.kind_name() == "else_clause" && !crate::util::is_else_if_clause(parent))
        || parent
            .child_by_field_name("alternative")
            .is_some_and(|alternative| alternative.id() == node.id())
}

/// The statement a C++ `attributed_statement` (`[[likely]] if (...)`) applies its attributes to,
/// or the node itself.
fn unwrap_attributed_statement(node: Node<'_>) -> Node<'_> {
    if node.kind_name() != "attributed_statement" {
        return node;
    }
    crate::util::named_children(node)
        .into_iter()
        .find(|child| !child.is_extra() && child.kind_name() != "attribute_declaration")
        .unwrap_or(node)
}

/// Switch branches that add no path. NIST SP 500-235 counts one path per case-labelled statement:
/// a label-only case shares the statement of the case below it, and that statement adds a path
/// unless one of its stacked labels is an unguarded default or catch-all (`case 3: default: g();`
/// and `default: case 3: g();` are the default outcome) or all of them are catch-alls. Guards are
/// charged separately, so a guarded catch-all never absorbs a case stacked with it.
fn is_pathless_switch_branch(node: Node<'_>) -> bool {
    if is_label_only_case(node) {
        return true;
    }
    let mut stacked = vec![node];
    let mut previous = node.prev_named_sibling();
    while let Some(sibling) = previous {
        if !crate::ncss::COMMENT_NODE_TYPES.contains(&sibling.kind_name()) {
            if !is_label_only_case(sibling) {
                break;
            }
            stacked.push(sibling);
        }
        previous = sibling.prev_named_sibling();
    }
    stacked
        .iter()
        .any(|label| is_default_switch_branch(*label) && !has_pattern_guard(*label))
        || stacked.iter().all(|label| is_default_switch_branch(*label))
}

/// A guard directly on the arm (C# `when`, Python `if`, Ruby `if`/`unless`) or inside its label or
/// pattern (Java `when`, Rust `if`).
fn has_pattern_guard(node: Node<'_>) -> bool {
    crate::util::named_children(node).into_iter().any(|child| {
        is_pattern_guard(child, Some(node))
            || crate::util::named_children(child)
                .into_iter()
                .any(|grandchild| is_pattern_guard(grandchild, Some(child)))
    })
}

/// Where the `else` keyword of `holder`, an else clause or an `if` holding one, starts, so that
/// one `else` scores once whether a configuration reads it as `else` or as `else if`.
fn else_keyword_start(holder: Node<'_>) -> usize {
    let keyword = all_children(holder)
        .into_iter()
        .find(|child| child.kind_name() == "else");
    keyword.unwrap_or(holder).start_byte()
}

/// A C/C++/JS/Java/C# case whose labels share the next case's statements; every grammar parses each
/// stacked label as its own case node.
fn is_label_only_case(node: Node<'_>) -> bool {
    match node.kind_name() {
        "case_statement" | "switch_section" => case_statement(node).is_none(),
        "switch_case" | "switch_default" => node.child_by_field_name("body").is_none(),
        "switch_block_statement_group" => non_comment_children(node)
            .iter()
            .all(|child| child.kind_name() == "switch_label"),
        _ => false,
    }
}

/// The first statement of a C, C++, or C# switch branch, which its path belongs to: which stacked
/// label holds it, or which statement comes first, can differ between preprocessor configurations.
fn case_statement(node: Node<'_>) -> Option<Node<'_>> {
    let children = || non_comment_children(node).into_iter();
    match node.kind_name() {
        "case_statement" => {
            let value = node.child_by_field_name("value").map(|value| value.id());
            children().find(|child| Some(child.id()) != value)
        }
        // A C# label is a pattern (`case 1:` parses as a constant pattern) plus an optional `when`
        // guard; anything else, a `#if` block included, is the section's body.
        "switch_section" => children().find(|child| {
            !(child.kind_name().ends_with("pattern")
                || child.kind_name() == "discard"
                || child.kind_name() == "when_clause")
        }),
        _ => None,
    }
}

fn is_default_switch_branch(node: Node<'_>) -> bool {
    let kind = node.kind_name();
    if kind == "switch_default" {
        return true;
    }
    if kind == "case_statement" {
        return node.child_by_field_name("value").is_none();
    }

    // Java `default:` groups and `default ->` rules: a label with no expression or pattern, or a
    // `case null, default` label, which holds the `default` keyword after the `null`.
    if kind == "switch_block_statement_group" || kind == "switch_rule" {
        return non_comment_children(node)
            .into_iter()
            .filter(|child| child.kind_name() == "switch_label")
            .any(|label| {
                non_comment_children(label).is_empty()
                    || crate::util::all_children(label)
                        .iter()
                        .any(|part| !part.is_named() && part.kind_name() == "default")
            });
    }

    // C# `default:` sections and catch-all (`_`, `var x`) labels and arms, and Kotlin `else ->`
    // entries. A guarded catch-all (`_ when cond =>`) is still a default arm: only its guard
    // branches, which is_pattern_guard charges, like Python's `case _ if cond:` and Rust's
    // `_ if cond =>`.
    if kind == "switch_section" {
        return node
            .child(0)
            .is_some_and(|first| first.kind_name() == "default")
            || crate::util::named_children(node)
                .into_iter()
                .any(is_csharp_catch_all_pattern);
    }
    if kind == "switch_expression_arm" {
        return crate::util::named_children(node)
            .first()
            .is_some_and(|first| is_csharp_catch_all_pattern(*first));
    }
    if kind == "when_entry" {
        return node.child_by_field_name("condition").is_none();
    }

    // Python arms with an irrefutable pattern are unconditional like `default`.
    // A bare `case y, z:` or `case y,:` is a sequence pattern: its elements are direct
    // case_pattern children separated by comma tokens of the clause itself.
    if kind == "case_clause" {
        let patterns: Vec<Node<'_>> = crate::util::named_children(node)
            .into_iter()
            .filter(|child| child.kind_name() == "case_pattern")
            .collect();
        return !all_children(node)
            .iter()
            .any(|child| child.kind_name() == ",")
            && matches!(patterns[..], [pattern] if is_python_irrefutable_pattern(pattern));
    }
    // Rust `_ =>` (optionally guarded) fallback arms.
    if kind == "match_arm" {
        return crate::util::named_children(node)
            .into_iter()
            .find(|child| child.kind_name() == "match_pattern")
            .is_some_and(|pattern| {
                // The guard keyword is anonymous, so filter all children, not just named ones.
                let parts: Vec<Node<'_>> = all_children(pattern)
                    .into_iter()
                    .filter(|child| !crate::ncss::COMMENT_NODE_TYPES.contains(&child.kind_name()))
                    .collect();
                matches!(parts[..], [first, ..] if first.kind_name() == "_")
                    && parts.get(1).is_none_or(|second| second.kind_name() == "if")
            });
    }

    // Ruby `in y` binds unconditionally.
    if kind == "in_clause" {
        return node
            .named_child(0)
            .is_some_and(|first| first.kind_name() == "identifier");
    }

    false
}

/// PEP 634's irrefutable patterns: the wildcard `_`, a capture `y`, a group `(p)`, `p as y`, and
/// `p | q` when `p` (or, for `|`, any alternative) is irrefutable. A group parses as a one-element
/// tuple pattern that differs from the real tuple `(p,)` only by the comma token.
fn is_python_irrefutable_pattern(node: Node<'_>) -> bool {
    match node.kind_name() {
        "_" => true,
        "case_pattern" => match non_comment_children(node)[..] {
            [] => all_children(node)
                .iter()
                .any(|child| child.kind_name() == "_"),
            [inner] => is_python_irrefutable_pattern(inner),
            _ => false,
        },
        "dotted_name" => matches!(
            non_comment_children(node)[..],
            [name] if name.kind_name() == "identifier"
        ),
        "tuple_pattern" => {
            !all_children(node)
                .iter()
                .any(|child| child.kind_name() == ",")
                && matches!(
                    non_comment_children(node)[..],
                    [inner] if is_python_irrefutable_pattern(inner)
                )
        }
        "as_pattern" => non_comment_children(node)
            .first()
            .is_some_and(|pattern| is_python_irrefutable_pattern(*pattern)),
        "union_pattern" => all_children(node)
            .into_iter()
            .any(is_python_irrefutable_pattern),
        _ => false,
    }
}

fn non_comment_children<'t>(node: Node<'t>) -> Vec<Node<'t>> {
    crate::util::named_children(node)
        .into_iter()
        .filter(|child| !crate::ncss::COMMENT_NODE_TYPES.contains(&child.kind_name()))
        .collect()
}

/// C# patterns that match every value: the discard `_` and `var x`/`var _`, possibly parenthesized
/// (but not a `var (a, b)` deconstruction, which requires a deconstructible value).
fn is_csharp_catch_all_pattern(node: Node<'_>) -> bool {
    if node.kind_name() == "parenthesized_pattern" {
        return crate::util::named_children(node)
            .into_iter()
            .find(|child| !crate::ncss::COMMENT_NODE_TYPES.contains(&child.kind_name()))
            .is_some_and(is_csharp_catch_all_pattern);
    }
    node.kind_name() == "discard"
        || (node.kind_name() == "declaration_pattern"
            && node
                .child_by_field_name("type")
                .is_some_and(|ty| ty.kind_name() == "implicit_type")
            && !crate::util::named_children(node)
                .iter()
                .any(|child| child.kind_name() == "parenthesized_variable_designation"))
}

/// The parent guard is required because the same tokens appear in non-boolean syntax (C++ `int&&`,
/// `operator&&`, Rust's empty closure parameter list `|| 5`).
fn is_boolean_operator(node: Node<'_>, parent: Option<Node<'_>>, code: &Source<'_>) -> bool {
    if node.is_named() || !BOOLEAN_OPERATORS.contains(&node_text(node, code)) {
        return false;
    }

    parent.is_some_and(|parent| {
        BOOLEAN_OPERATOR_PARENT_TYPES.contains(&parent.kind_name())
            || parent.kind_name().starts_with("preproc_")
                && parent.child_by_field_name("operator") == Some(node)
    })
}

/// A Ruby `case ... else` arm (see count_plain_else_branches).
fn is_case_else_parent(parent: Option<Node<'_>>) -> bool {
    parent.is_some_and(|parent| parent.kind_name() == "case" || parent.kind_name() == "case_match")
}
