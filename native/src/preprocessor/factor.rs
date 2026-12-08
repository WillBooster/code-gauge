use super::{components, Component, Search};
use crate::types::FunctionMetrics;
use smtlite::Model;

#[derive(Clone, Copy, Default)]
pub(crate) struct Totals(pub u64, pub u64);

impl Totals {
    fn max(self, other: Self) -> Self {
        Self(self.0.max(other.0), self.1.max(other.1))
    }
}

pub(super) fn maximize(
    search: &mut Search<'_>,
    functions: &[FunctionMetrics],
    gates: &[Vec<usize>],
    fixed: &[Option<bool>],
    models: &[&Model],
    focus: &[bool],
    measure: &mut impl FnMut(&str) -> Result<Totals, String>,
) -> Result<Totals, String> {
    let owners = components::components(
        search.code,
        search.headers,
        functions,
        fixed,
        search.language == "cpp",
    );
    let root = Component {
        owners: &owners,
        index: owners[0],
        baseline: models,
        fixed,
    };
    let mut base = Totals::default();
    search
        .explore(root, true, |source| {
            base = measure(source)?;
            Ok(true)
        })?
        .ok_or("infeasible preprocessor baseline")?;
    let mut gains = Totals::default();
    let indices: std::collections::BTreeSet<_> = owners
        .iter()
        .zip(focus)
        .filter(|(_, enabled)| **enabled)
        .map(|(&owner, _)| owner)
        .collect();
    for index in indices {
        let component = Component {
            owners: &owners,
            index,
            baseline: models,
            fixed,
        };
        let gate = gates.iter().find(|g| {
            owners[g[0]] == index
                && fixed[g[0]].is_none()
                && fixed
                    .iter()
                    .filter(|choice| choice.is_some())
                    .take(32)
                    .count()
                    < 32
        });
        let mut best = base;
        if let Some(tests) = gate {
            let members: Vec<_> = owners.iter().map(|o| *o == index).collect();
            for arm in 0..=tests.len() {
                let mut choices = fixed.to_vec();
                for (j, &test) in tests.iter().enumerate() {
                    choices[test] = Some(j == arm);
                }
                let alternative = Component {
                    fixed: &choices,
                    ..component
                };
                let Some((unchanged, assignment)) =
                    search.explore(alternative, true, |_| Ok(true))?
                else {
                    continue;
                };
                let selected: Vec<_> = models
                    .iter()
                    .zip(&members)
                    .map(|(&m, &inside)| if inside && !unchanged { &assignment } else { m })
                    .collect();
                best = best.max(maximize(
                    search, functions, gates, &choices, &selected, &members, measure,
                )?);
            }
        } else {
            search.explore(component, true, |source| {
                best = best.max(measure(source)?);
                Ok(false)
            })?;
        }
        gains.0 += best.0 - base.0;
        gains.1 += best.1 - base.1;
    }
    Ok(Totals(base.0 + gains.0, base.1 + gains.1))
}
