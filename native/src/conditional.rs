//! The complexity of a C, C++, or C# file as written: the code of every arm that some
//! configuration activates counts, and conditional groups inside function bodies count like the
//! control flow they express. Each configuration of a covering set is measured, and the
//! increments of all of them are merged by their positions in the original file.

mod merge;

use std::ops::Range;

use tree_sitter::Node;

use crate::complexity::{LanguageSets, Scan};
use crate::languages::LanguageDefinition;
use crate::preprocessor::{Conditional, Coverage, Directives, Selection, Space};
use crate::recording::{Increment, Level, Recording, DIRECTIVE_KIND};

use crate::tree_index::{visit_named_nodes, TreeIndex};
use crate::types::FunctionMetrics;
use crate::util::Source;
pub(crate) use merge::{FileComplexity, Merged};

/// The configurations to measure a file in, and the conditional groups that score like control
/// flow.
pub(crate) struct Plan<'d> {
    directives: &'d Directives<'d>,
    pub selections: Vec<Selection>,
    groups: Vec<Group>,
    arms: ArmDepth,
}

/// A conditional group inside a function body with at least two arms that configurations
/// activate, counting the empty arm of a group without `#else`, so that the reader faces a branch.
struct Group {
    arms: Vec<Arm>,
}

/// A conditional arm with its ranges in UTF-16 bytes.
struct Arm {
    header: usize,
    directive: Range<usize>,
    code: Range<usize>,
    role: Role,
    /// The cyclomatic and cognitive complexity of the logical operators in the condition.
    condition: (u64, u64),
}

/// The control flow that an arm's directive expresses. Arms that no configuration activates are
/// left out, so the first arm left is the `if` even when its directive is an `#elif`.
enum Role {
    If,
    Elif,
    Else,
}

/// How many arms of branching groups enclose each offset.
struct ArmDepth {
    starts: Vec<usize>,
    ends: Vec<usize>,
}

/// UTF-16 byte offsets, as the trees of the configurations report positions, of the original
/// file's UTF-8 offsets.
struct Offsets {
    /// The UTF-16 unit before each UTF-8 byte, for a file that is not ASCII.
    units: Option<Vec<u32>>,
}

impl<'d> Plan<'d> {
    pub fn new(
        directives: &'d Directives<'d>,
        physical: &Source<'_>,
        language: &LanguageDefinition,
    ) -> Result<Self, String> {
        let offsets = Offsets::new(physical.code);
        let searched = directives.arms_with_code();
        let Coverage {
            mut selections,
            mut space,
        } = directives.coverage_of(&searched)?;
        if language.name == "cpp" && physical.cpp_text().contains("namespace") {
            cover_guarded_namespaces(directives, physical, &mut selections, &mut space)?;
        }
        let groups = groups_in_function_bodies(
            directives,
            &searched,
            &mut selections,
            &mut space,
            &offsets,
            language,
        )?;
        let groups = branching_groups(groups, &selections, &mut space, &offsets, language)?;
        let arms = ArmDepth::new(&groups);
        Ok(Self {
            directives,
            selections,
            groups,
            arms,
        })
    }

    /// The text that `selection` shows.
    pub fn text(&self, selection: &Selection) -> String {
        self.directives.text(selection)
    }

    /// Runs `measure` with how to scan the tree of `selection` rooted at `root`.
    pub fn scan<R>(
        &self,
        selection: &Selection,
        root: Node<'_>,
        measure: impl FnOnce(&Scan<'_>) -> R,
    ) -> R {
        let tokens: Vec<_> = self
            .opened(selection)
            .map(|group| first_code_token(root, group.arms[0].code.start))
            .collect();
        let arms = self.groups.iter().flat_map(|group| &group.arms);
        let around = |range: Range<usize>| {
            arms.clone()
                .filter(move |a| a.code.start <= range.start && range.end <= a.code.end)
        };
        measure(&Scan {
            arm_depth: &|offset| self.arms.at(offset),
            arms_around: &|range| around(range).count() as u64,
            tokens: &tokens,
        })
    }

    /// The groups whose first arm `selection` activates, in whose tree their nesting is read.
    fn opened<'a>(&'a self, selection: &'a Selection) -> impl Iterator<Item = &'a Group> + 'a {
        self.groups
            .iter()
            .filter(move |group| selection.active(group.arms[0].header))
    }

    /// Adds the measurement of `selection` to `merged`.
    pub fn merge(&self, merged: &mut Merged, selection: &Selection, configuration: Measured) {
        let Measured {
            mut recording,
            functions,
            global_statements,
        } = configuration;
        let opened: Vec<_> = self.opened(selection).collect();
        for (group, level) in opened
            .into_iter()
            .zip(std::mem::take(&mut recording.levels))
        {
            if let Some(level) = level {
                self.score(group, level, &mut recording);
            }
        }
        merged.add(recording, functions, global_statements);
    }

    /// Records what `group` adds where `level` describes the code starting at its first arm.
    fn score(&self, group: &Group, level: Level, recording: &mut Recording) {
        let arms = self.arms.at(group.arms[0].directive.start);
        let depth = level.structural + arms + 1;
        recording.max_nesting = recording.max_nesting.max(depth);
        for arm in &group.arms {
            let (cyclomatic, flat, sensitive) = match arm.role {
                Role::If => (1, 0, 1),
                Role::Elif => (1, 1, 0),
                Role::Else => (0, 1, 0),
            };
            recording.increments.push(Increment {
                origin: (arm.directive.start, DIRECTIVE_KIND),
                owner: level.owner,
                own_body: true,
                cyclomatic: cyclomatic + arm.condition.0,
                flat: flat + arm.condition.1,
                sensitive,
                nesting: level.cognitive + arms,
            });
        }
        let Some(owner) = level.owner else {
            return;
        };
        let function = &mut recording.functions[owner];
        function.nesting_depth = function
            .nesting_depth
            .max(depth.saturating_sub(function.entry_structural));
    }
}

/// What the measurement of one configuration gives to merge.
pub(crate) struct Measured {
    pub recording: Recording,
    pub functions: Vec<FunctionMetrics>,
    pub global_statements: usize,
}

fn cover_guarded_namespaces(
    directives: &Directives<'_>,
    source: &Source<'_>,
    selections: &mut Vec<Selection>,
    space: &mut Space<'_>,
) -> Result<(), String> {
    let arms: Vec<_> = directives
        .conditionals()
        .into_iter()
        .flat_map(|group| group.arms.into_iter().map(move |arm| (arm, group.end)))
        .filter(|(arm, _)| selections.iter().any(|view| view.active(arm.header)))
        .collect();
    for (scope, end) in &arms {
        if selections.iter().all(|view| view.active(scope.header))
            || !opens_namespace(&source.code[scope.code.clone()])
        {
            continue;
        }
        for (arm, _) in &arms {
            if arm.header <= *end
                || selections
                    .iter()
                    .any(|view| view.active(scope.header) && view.active(arm.header))
            {
                continue;
            }
            if let Some(view) = space.activate_together(scope.header, arm.header)? {
                selections.push(view);
            }
        }
    }
    Ok(())
}

fn opens_namespace(code: &str) -> bool {
    if !code.contains("namespace") {
        return false;
    }
    let mut braces = Vec::new();
    crate::cpp::visit_scope_events(code, &[], |_, event| match event {
        crate::cpp::ScopeEvent::Open(parts) => braces.push(!parts.is_empty()),
        crate::cpp::ScopeEvent::Close => {
            braces.pop();
        }
        _ => {}
    });
    braces.contains(&true)
}

/// The first token at or after `offset` that is not an extra such as a comment, or the whole
/// tree if none.
fn first_code_token(root: Node<'_>, offset: usize) -> Range<usize> {
    let mut cursor = root.walk();
    if cursor.goto_first_child_for_byte(offset).is_none() {
        return root.byte_range();
    }
    loop {
        let node = cursor.node();
        let is_leaf = node.child_count() == 0;
        if node.end_byte() <= offset || node.is_extra() || is_leaf && node.start_byte() < offset {
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    return root.byte_range();
                }
            }
        } else if is_leaf {
            return node.byte_range();
        } else {
            cursor.goto_first_child();
        }
    }
}

/// The groups inside function bodies that may branch. The arms of those groups outside
/// `searched` are searched for here, and the configurations that activate them join `selections`.
fn groups_in_function_bodies(
    directives: &Directives<'_>,
    searched: &[bool],
    selections: &mut Vec<Selection>,
    space: &mut Space<'_>,
    offsets: &Offsets,
    language: &LanguageDefinition,
) -> Result<Vec<Conditional>, String> {
    let unsearched = |group: &Conditional| group.arms.iter().any(|arm| !searched[arm.header]);
    let mut groups: Vec<_> = (directives.conditionals().into_iter())
        .filter(|group| unsearched(group) || Candidate::read(group.clone(), selections).is_some())
        .collect();
    let directives_at: Vec<Vec<Range<usize>>> = (groups.iter())
        .map(|group| {
            (group.arms.iter())
                .map(|arm| offsets.range(&arm.directive))
                .collect()
        })
        .collect();
    let mut inside = vec![false; groups.len()];
    let mut tried = vec![false; searched.len()];
    let mut parsed = 0;
    while parsed < selections.len() {
        for selection in &selections[parsed..] {
            if inside.iter().all(|&inside| inside) {
                break;
            }
            with_view(directives, selection, language, |root| {
                let bodies = function_bodies(root, language);
                mark_inside(&bodies, selection, &groups, &directives_at, &mut inside);
            })?;
        }
        parsed = selections.len();
        let arms = (groups.iter().zip(&inside))
            .filter(|(_, inside)| **inside)
            .flat_map(|(group, _)| &group.arms);
        for arm in arms {
            if !searched[arm.header]
                && !std::mem::replace(&mut tried[arm.header], true)
                && !selections
                    .iter()
                    .any(|selection| selection.active(arm.header))
            {
                selections.extend(space.activate(arm.header)?);
            }
        }
    }
    let mut inside = inside.into_iter();
    groups.retain(|_| inside.next().unwrap_or(false));
    Ok(groups)
}

/// The parsed text of one configuration.
fn with_view<R>(
    directives: &Directives<'_>,
    selection: &Selection,
    language: &LanguageDefinition,
    visit: impl FnOnce(Node<'_>) -> R,
) -> Result<R, String> {
    let text = directives.text(selection);
    let (tree, _) = crate::measure::parse_source(&text, language)?;
    let _index = TreeIndex::new(&tree, language)?;
    Ok(visit(tree.root_node()))
}

/// The function bodies that no other function body encloses, in order. A function's lambdas can
/// lie outside its body, as in a member initializer list.
fn function_bodies(root: Node<'_>, language: &LanguageDefinition) -> Vec<Range<usize>> {
    let sets = LanguageSets::of(language);
    let mut bodies = Vec::new();
    visit_named_nodes(root, |node| {
        if crate::complexity::is_function_boundary(node, &sets.function_nodes) {
            bodies.extend(crate::measure::function_body(node).map(|body| {
                // A function-try-block's member initializers precede its compound body.
                let compound = (body.kind() == "try_statement")
                    .then(|| body.child_by_field_name("body"))
                    .flatten();
                compound.unwrap_or(body).start_byte()..body.end_byte()
            }));
        }
    });
    bodies.sort_by_key(|body| (body.start, std::cmp::Reverse(body.end)));
    let mut outermost: Vec<Range<usize>> = Vec::new();
    for body in bodies {
        if outermost.last().is_none_or(|last| last.end <= body.start) {
            outermost.push(body);
        }
    }
    outermost
}

/// Marks in `inside` each group that `selection` reaches with the directive of its first active
/// arm, at `directives_at`, inside one of the `bodies`, which are sorted and disjoint.
fn mark_inside(
    bodies: &[Range<usize>],
    selection: &Selection,
    groups: &[Conditional],
    directives_at: &[Vec<Range<usize>>],
    inside: &mut [bool],
) {
    let in_body = |directive: &Range<usize>| {
        let body = bodies.partition_point(|body| body.end < directive.end);
        bodies
            .get(body)
            .is_some_and(|body| body.start <= directive.start)
    };
    for ((group, at), inside) in groups.iter().zip(directives_at).zip(inside) {
        let opener = (0..group.arms.len())
            .find(|&i| selection.active(group.arms[i].header))
            .unwrap_or(0);
        *inside = *inside || selection.active(group.end) && in_body(&at[opener]);
    }
}

/// The groups among `groups` that have at least two arms that configurations activate.
fn branching_groups(
    groups: Vec<Conditional>,
    selections: &[Selection],
    space: &mut Space<'_>,
    offsets: &Offsets,
    language: &LanguageDefinition,
) -> Result<Vec<Group>, String> {
    let candidates: Vec<_> = (groups.into_iter())
        .filter_map(|group| Candidate::read(group, selections))
        .collect();
    let undecided: Vec<_> = (candidates.iter())
        .filter(|candidate| candidate.undecided)
        .map(|candidate| candidate.group.clone())
        .collect();
    let mut falls_through = space.fall_through(&undecided)?.into_iter();
    let mut groups = Vec::new();
    for candidate in candidates {
        if candidate.undecided && !falls_through.next().unwrap_or(false) {
            continue;
        }
        groups.push(candidate.into_group(offsets, language));
    }
    Ok(groups)
}

/// A group that may branch, with the arms that configurations activate.
struct Candidate {
    group: Conditional,
    live: Vec<usize>,
    /// Whether the group branches only if some configuration reaches it without activating its
    /// one active arm, which no configuration of the covering set does.
    undecided: bool,
}

impl Candidate {
    fn read(group: Conditional, selections: &[Selection]) -> Option<Self> {
        let reached: Vec<_> = (selections.iter())
            .filter(|selection| selection.active(group.end))
            .collect();
        let active = |header: usize| reached.iter().any(|selection| selection.active(header));
        let live: Vec<_> = (0..group.arms.len())
            .filter(|&i| active(group.arms[i].header))
            .collect();
        live.first()?;
        // A group with `#else` always activates an arm.
        let falls_through = !group.has_else
            && reached
                .iter()
                .any(|selection| (group.arms.iter()).all(|arm| !selection.active(arm.header)));
        let undecided = live.len() == 1 && !group.has_else && !falls_through;
        (live.len() + usize::from(falls_through) >= 2 || undecided).then_some(Self {
            group,
            live,
            undecided,
        })
    }

    fn into_group(self, offsets: &Offsets, language: &LanguageDefinition) -> Group {
        let arms = (self.live.iter().enumerate())
            .map(|(i, &written)| {
                let arm = &self.group.arms[written];
                let role = match (i, arm.is_else) {
                    (0, _) => Role::If,
                    (_, true) => Role::Else,
                    (_, false) => Role::Elif,
                };
                Arm {
                    header: arm.header,
                    directive: offsets.range(&arm.directive),
                    code: offsets.range(&arm.code),
                    role,
                    condition: arm.condition.as_ref().map_or((0, 0), |condition| {
                        condition_complexity(language, condition)
                    }),
                }
            })
            .collect();
        Group { arms }
    }
}

/// The complexity of the logical operators in a directive's condition, counted as in the
/// condition of an `if`.
fn condition_complexity(language: &LanguageDefinition, condition: &str) -> (u64, u64) {
    let snippet = format!("#if {condition}\n#endif\n");
    let mut parser = tree_sitter::Parser::new();
    if parser.set_language(&language.grammar()).is_err() {
        return (0, 0);
    }
    let units: Vec<u16> = snippet.encode_utf16().collect();
    let Some(tree) = parser.parse_utf16_le(&units) else {
        return (0, 0);
    };
    let Ok(_index) = TreeIndex::new(&tree, language) else {
        return (0, 0);
    };
    let source = Source::plain(&snippet);
    let metrics = crate::complexity::measure_function_body_metrics(
        tree.root_node(),
        LanguageSets::of(language),
        &source,
        None,
    );
    (metrics.top_level_decisions, metrics.cognitive_complexity)
}

impl ArmDepth {
    fn new(groups: &[Group]) -> Self {
        let arms = groups.iter().flat_map(|group| &group.arms);
        let mut starts: Vec<_> = arms.clone().map(|arm| arm.code.start).collect();
        let mut ends: Vec<_> = arms.map(|arm| arm.code.end).collect();
        starts.sort_unstable();
        ends.sort_unstable();
        Self { starts, ends }
    }

    /// Arms nest or are disjoint, so the arms that start at or before `offset` and have not
    /// ended there enclose it.
    fn at(&self, offset: usize) -> u64 {
        let started = self.starts.partition_point(|&start| start <= offset);
        let ended = self.ends.partition_point(|&end| end <= offset);
        (started - ended) as u64
    }
}

impl Offsets {
    fn new(code: &str) -> Self {
        let units = (!code.is_ascii()).then(|| {
            let mut units = Vec::with_capacity(code.len() + 1);
            let mut unit = 0u32;
            for c in code.chars() {
                units.extend(std::iter::repeat_n(unit, c.len_utf8()));
                unit += c.len_utf16() as u32;
            }
            units.push(unit);
            units
        });
        Self { units }
    }

    fn range(&self, range: &Range<usize>) -> Range<usize> {
        self.at(range.start)..self.at(range.end)
    }

    fn at(&self, offset: usize) -> usize {
        2 * self
            .units
            .as_ref()
            .map_or(offset, |units| units[offset] as usize)
    }
}
