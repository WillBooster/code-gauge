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

pub(super) struct Partition<'a> {
    pub functions: &'a [FunctionMetrics],
    pub gates: &'a [Vec<usize>],
}

impl Partition<'_> {
    pub fn maximize(
        &self,
        search: &mut Search<'_>,
        fixed: &[Option<bool>],
        models: &[&Model],
        focus: &[bool],
        measure: &mut impl FnMut(&str) -> Result<Totals, String>,
    ) -> Result<Totals, String> {
        let owners = components::components(
            search.code,
            search.headers,
            self.functions,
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
            let best = self.component_maximum(search, component, base, measure)?;
            gains.0 += best.0 - base.0;
            gains.1 += best.1 - base.1;
        }
        Ok(Totals(base.0 + gains.0, base.1 + gains.1))
    }

    fn component_maximum(
        &self,
        search: &mut Search<'_>,
        component: Component<'_>,
        mut best: Totals,
        measure: &mut impl FnMut(&str) -> Result<Totals, String>,
    ) -> Result<Totals, String> {
        let can_partition = component.fixed.iter().flatten().take(32).count() < 32;
        let gate = self.gates.iter().find(|g| {
            can_partition
                && component.owners[g[0]] == component.index
                && component.fixed[g[0]].is_none()
        });
        let Some(tests) = gate else {
            search.explore(component, true, |source| {
                best = best.max(measure(source)?);
                Ok(false)
            })?;
            return Ok(best);
        };
        let members: Vec<_> = component
            .owners
            .iter()
            .map(|&o| o == component.index)
            .collect();
        for arm in 0..=tests.len() {
            let mut choices = component.fixed.to_vec();
            for (j, &test) in tests.iter().enumerate() {
                choices[test] = Some(j == arm);
            }
            let alternative = Component {
                fixed: &choices,
                ..component
            };
            let Some((unchanged, assignment)) = search.explore(alternative, true, |_| Ok(true))?
            else {
                continue;
            };
            let selected: Vec<_> = component
                .baseline
                .iter()
                .zip(&members)
                .map(|(&previous, &inside)| {
                    if inside && !unchanged {
                        &assignment
                    } else {
                        previous
                    }
                })
                .collect();
            best = best.max(self.maximize(search, &choices, &selected, &members, measure)?);
        }
        Ok(best)
    }
}
