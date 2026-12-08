use crate::measure::{Configuration, PhysicalFunctions};
use crate::types::{FunctionMetrics, NativeMetrics};
type FunctionKey = (usize, Option<String>);
pub(crate) fn apply(
    metrics: &mut NativeMetrics,
    code: &crate::util::Source<'_>,
    language: &str,
    mut measure: impl FnMut(&str, &PhysicalFunctions) -> Result<Configuration, String>,
) -> Result<(), String> {
    let originals = metrics
        .functions
        .iter()
        .map(|f| ((f.anchor, f.name.clone()), f))
        .collect();
    let mut nesting = 0;
    let mut maximum = 0;
    let mut cognitive_maximum = 0;
    let mut functions = std::collections::BTreeMap::new();
    let conditional = super::visit(code, language, &mut |source| {
        let configured = measure(source, &originals)?;
        nesting = nesting.max(configured.nesting_depth);
        maximum = maximum.max(configured.cyclomatic_complexity);
        cognitive_maximum = cognitive_maximum.max(configured.cognitive_complexity);
        for function in configured.functions {
            record(&mut functions, function);
        }
        Ok(())
    })?;
    if conditional {
        metrics.nesting_depth = nesting;
        metrics.cyclomatic_complexity = maximum;
        metrics.cognitive_complexity = cognitive_maximum;
        metrics.functions.retain_mut(|f| {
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
            }
            true
        });
        metrics.functions.extend(functions.into_values());
        metrics
            .functions
            .sort_by_key(|f| (f.start_line, f.start_column));
        metrics.max_cognitive_complexity = metrics
            .functions
            .iter()
            .map(|f| f.cognitive_complexity)
            .max()
            .unwrap_or(0);
    }
    Ok(())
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
            let best: &mut FunctionMetrics = entry.get_mut();
            let nesting = best.nesting_depth.max(function.nesting_depth);
            let start = (best.start_line, best.start_column)
                .min((function.start_line, function.start_column));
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
    }
}
