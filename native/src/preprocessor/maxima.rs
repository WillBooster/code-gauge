use crate::measure::{Configuration, PhysicalFunctions};
use crate::types::FunctionMetrics;
type FunctionKey = (usize, Option<String>);
pub(crate) fn apply(
    physical_functions: &mut Vec<FunctionMetrics>,
    code: &crate::util::Source<'_>,
    language: &str,
    mut measure: impl FnMut(&str, &PhysicalFunctions) -> Result<Configuration, String>,
) -> Result<Option<(u64, u64, u64)>, String> {
    if !matches!(language, "c" | "cpp" | "csharp") || !code.code.contains('#') {
        return Ok(None);
    }
    let originals = physical_functions
        .iter()
        .map(|f| ((f.anchor, f.name.clone()), f))
        .collect();
    let mut nesting = 0;
    let mut component_maxima = Vec::new();
    let mut baseline = None;
    let mut functions = std::collections::BTreeMap::new();
    let conditional = super::visit(
        code,
        language,
        physical_functions,
        &mut |component, source| {
            let configured = measure(source, &originals)?;
            nesting = nesting.max(configured.nesting_depth);
            let values = (
                configured.cyclomatic_complexity,
                configured.cognitive_complexity,
            );
            baseline.get_or_insert(values);
            if component == component_maxima.len() {
                component_maxima.push(values);
            }
            let current = &mut component_maxima[component];
            current.0 = current.0.max(values.0);
            current.1 = current.1.max(values.1);
            for function in configured.functions {
                record(&mut functions, function);
            }
            Ok(())
        },
    )?;
    if conditional {
        let baseline = baseline.expect("feasible configuration");
        let cyclomatic = baseline.0
            + component_maxima
                .iter()
                .map(|v| v.0 - baseline.0)
                .sum::<u64>();
        let cognitive = baseline.1
            + component_maxima
                .iter()
                .map(|v| v.1 - baseline.1)
                .sum::<u64>();
        merge_functions(physical_functions, functions);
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
        }
        true
    });
    physical_functions.extend(functions.into_values());
    physical_functions.sort_by_key(|f| (f.start_line, f.start_column));
}
