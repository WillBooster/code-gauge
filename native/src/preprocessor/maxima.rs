use crate::types::{FunctionMetrics, NativeMetrics};
type FunctionKey = (usize, usize, Option<String>);
pub(crate) fn apply(
    metrics: &mut NativeMetrics,
    code: &crate::util::Source<'_>,
    language: &str,
    mut measure: impl FnMut(&str) -> Result<NativeMetrics, String>,
) -> Result<(), String> {
    let mut maximum = 0;
    let mut cognitive_maximum = 0;
    let mut functions = std::collections::BTreeMap::new();
    let conditional = super::visit(code, language, &mut |source| {
        let configured = measure(source)?;
        maximum = maximum.max(configured.cyclomatic_complexity);
        cognitive_maximum = cognitive_maximum.max(configured.cognitive_complexity);
        for function in configured.functions {
            record(&mut functions, function);
        }
        Ok(())
    })?;
    if conditional {
        metrics.cyclomatic_complexity = maximum;
        metrics.cognitive_complexity = cognitive_maximum;
        metrics.functions.retain_mut(|f| {
            let Some(best) = functions.remove(&(f.start_line, f.start_column, f.name.clone()))
            else {
                return false;
            };
            if (best.end_line, best.end_column) != (f.end_line, f.end_column) {
                *f = best;
            } else {
                f.cyclomatic_complexity = best.cyclomatic_complexity;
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
    let key = (
        function.start_line,
        function.start_column,
        function.name.clone(),
    );
    match functions.entry(key) {
        std::collections::btree_map::Entry::Vacant(entry) => {
            entry.insert(function);
        }
        std::collections::btree_map::Entry::Occupied(mut entry) => {
            let best: &mut FunctionMetrics = entry.get_mut();
            let cyclomatic = best
                .cyclomatic_complexity
                .max(function.cyclomatic_complexity);
            if function.cognitive_complexity > best.cognitive_complexity {
                *best = function;
            }
            best.cyclomatic_complexity = cyclomatic;
        }
    }
}
