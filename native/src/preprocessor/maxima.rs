mod bodies;
use crate::measure::{Configuration, PhysicalFunctions};
use crate::types::{DirectiveCondition, FunctionMetrics, MaximizingConfigurations};
type FunctionKey = (usize, Option<String>);
pub(crate) fn apply(
    physical_functions: &mut Vec<FunctionMetrics>,
    code: &crate::util::Source<'_>,
    language: &str,
    mut measure: impl FnMut(&super::Projection, &PhysicalFunctions) -> Result<Configuration, String>,
) -> Result<Option<(u64, u64, u64)>, String> {
    if !super::has_directive_marker(code.code, language) {
        return Ok(None);
    }
    let originals = physical_functions
        .iter()
        .map(|f| ((f.anchor, f.name.clone()), f))
        .collect();
    let mut bodies = bodies::Bodies::default();
    let mut nesting = 0;
    let mut functions = std::collections::BTreeMap::new();
    let groups = Groups::new(code, language);
    let maximum = super::visit(code, language, &mut |source, include_scores| {
        let configured = measure(source, &originals)?;
        nesting = nesting.max(configured.nesting_depth);
        let mut scores = Vec::new();
        let conditions = groups.lines(&source.conditions);
        for mut function in configured.functions {
            function.maximizing_configurations = witness(&conditions, &function);
            if include_scores {
                scores.push((
                    (function.anchor, function.name.clone()),
                    function.cyclomatic_complexity,
                    function.cognitive_complexity,
                ));
            }
            bodies.observe(&function);
            record(&mut functions, function);
        }
        let totals = super::factor::Totals {
            decisions: configured.cyclomatic_complexity
                - u64::from(configured.global_statements > 0),
            script_statements: configured.global_statements as i64,
            cognitive: configured.cognitive_complexity,
        };
        Ok(super::factor::Scores {
            totals,
            functions: scores,
        })
    })?;
    if let Some(maximum) = maximum {
        let cyclomatic = maximum.decisions + u64::from(maximum.script_statements > 0);
        let cognitive = maximum.cognitive;
        merge_functions(physical_functions, functions);
        bodies.merge(physical_functions);
        return Ok(Some((cyclomatic, cognitive, nesting)));
    }
    Ok(None)
}

fn record(
    functions: &mut std::collections::BTreeMap<FunctionKey, FunctionMetrics>,
    function: FunctionMetrics,
) {
    let key = (function.anchor, function.name.clone());
    match functions.entry(key) {
        std::collections::btree_map::Entry::Vacant(entry) => {
            entry.insert(function);
        }
        std::collections::btree_map::Entry::Occupied(mut entry) => {
            update(entry.get_mut(), function);
        }
    }
}

/// The conditions of the projection whose `#if`...`#endif` group overlaps the function.
fn witness(
    conditions: &[(usize, usize, bool)],
    function: &FunctionMetrics,
) -> MaximizingConfigurations {
    let witness: Vec<_> = conditions
        .iter()
        .filter(|&&(line, end, _)| line <= function.end_line && end >= function.start_line)
        .map(|&(line, _, satisfied)| DirectiveCondition { line, satisfied })
        .collect();
    MaximizingConfigurations {
        cognitive_complexity: witness.clone(),
        cyclomatic_complexity: witness.clone(),
        nesting_depth: witness,
    }
}

struct Groups {
    line_starts: Vec<usize>,
    /// The directive start offset of each `#if`/`#elif` mapped to the end of its `#endif`.
    ends: rustc_hash::FxHashMap<usize, usize>,
}

impl Groups {
    fn new(code: &crate::util::Source<'_>, language: &str) -> Self {
        let mut ends = rustc_hash::FxHashMap::default();
        let mut open = Vec::<Vec<usize>>::new();
        for (range, name, _) in code.directives(language == "csharp") {
            match name.as_str() {
                "if" | "ifdef" | "ifndef" => open.push(vec![range.start]),
                "elif" | "elifdef" | "elifndef" => {
                    if let Some(group) = open.last_mut() {
                        group.push(range.start);
                    }
                }
                "endif" => {
                    for start in open.pop().unwrap_or_default() {
                        ends.insert(start, range.end);
                    }
                }
                _ => {}
            }
        }
        let line_starts = std::iter::once(0)
            .chain(code.code.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        Self { line_starts, ends }
    }

    /// Each condition's line, the line ending its group, and its value.
    fn lines(&self, conditions: &[(usize, bool)]) -> Vec<(usize, usize, bool)> {
        let line_of = |offset: usize| self.line_starts.partition_point(|&start| start <= offset);
        conditions
            .iter()
            .map(|&(at, satisfied)| {
                let end = self.ends.get(&at).map_or(at, |&end| end - 1);
                (line_of(at), line_of(end), satisfied)
            })
            .collect()
    }
}

fn update(best: &mut FunctionMetrics, mut function: FunctionMetrics) {
    let start =
        (best.start_line, best.start_column).min((function.start_line, function.start_column));
    let mut nesting = (
        best.nesting_depth,
        std::mem::take(&mut best.maximizing_configurations.nesting_depth),
    );
    if function.nesting_depth > nesting.0 {
        nesting = (
            function.nesting_depth,
            std::mem::take(&mut function.maximizing_configurations.nesting_depth),
        );
    }
    let mut cyclomatic = (
        best.cyclomatic_complexity,
        std::mem::take(&mut best.maximizing_configurations.cyclomatic_complexity),
    );
    if function.cyclomatic_complexity > cyclomatic.0 {
        cyclomatic = (
            function.cyclomatic_complexity,
            std::mem::take(&mut function.maximizing_configurations.cyclomatic_complexity),
        );
    }
    if function.cognitive_complexity > best.cognitive_complexity {
        *best = function;
    }
    (best.start_line, best.start_column) = start;
    (
        best.nesting_depth,
        best.maximizing_configurations.nesting_depth,
    ) = nesting;
    (
        best.cyclomatic_complexity,
        best.maximizing_configurations.cyclomatic_complexity,
    ) = cyclomatic;
}

fn merge_functions(
    physical_functions: &mut Vec<FunctionMetrics>,
    mut functions: std::collections::BTreeMap<FunctionKey, FunctionMetrics>,
) {
    physical_functions.retain_mut(|f| {
        let Some(best) = functions.remove(&(f.anchor, f.name.clone())) else {
            return false;
        };
        if (best.end_line, best.end_column) != (f.end_line, f.end_column) {
            *f = best;
        } else {
            f.cyclomatic_complexity = best.cyclomatic_complexity;
            f.nesting_depth = best.nesting_depth;
            f.cognitive_complexity = best.cognitive_complexity;
            f.cognitive_blocks = best.cognitive_blocks;
            f.maximizing_configurations = best.maximizing_configurations;
        }
        true
    });
    physical_functions.extend(functions.into_values());
    physical_functions.sort_by_key(|f| (f.start_line, f.start_column));
}
