mod bodies;
use crate::measure::{Configuration, PhysicalFunctions};
use crate::types::{DirectiveCondition, FunctionMetrics};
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
    let line_starts: Vec<_> = std::iter::once(0)
        .chain(code.code.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    let maximum = super::visit(code, language, &mut |source, include_scores| {
        let configured = measure(source, &originals)?;
        nesting = nesting.max(configured.nesting_depth);
        let mut scores = Vec::new();
        let conditions: Vec<_> = source
            .conditions
            .iter()
            .map(|&(at, satisfied)| (line_starts.partition_point(|&start| start <= at), satisfied))
            .collect();
        for mut function in configured.functions {
            function.cognitive_configuration = conditions
                .iter()
                .filter(|(line, _)| (function.start_line..=function.end_line).contains(line))
                .map(|&(line, satisfied)| DirectiveCondition { line, satisfied })
                .collect();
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

fn update(best: &mut FunctionMetrics, function: FunctionMetrics) {
    let nesting = best.nesting_depth.max(function.nesting_depth);
    let start =
        (best.start_line, best.start_column).min((function.start_line, function.start_column));
    let cyclomatic = best
        .cyclomatic_complexity
        .max(function.cyclomatic_complexity);
    if function.cognitive_complexity > best.cognitive_complexity {
        *best = function;
    }
    (best.start_line, best.start_column) = start;
    best.nesting_depth = nesting;
    best.cyclomatic_complexity = cyclomatic;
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
            f.cognitive_configuration = best.cognitive_configuration;
        }
        true
    });
    physical_functions.extend(functions.into_values());
    physical_functions.sort_by_key(|f| (f.start_line, f.start_column));
}
