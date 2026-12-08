use super::{components, Component, Search};
use smtlite::Model;
use std::ops::Range;

#[derive(Clone, Copy, Default)]
pub(crate) struct Totals {
    pub decisions: u64,
    pub script_statements: i64,
    pub cognitive: u64,
}

impl Totals {
    fn max(self, other: Self) -> Self {
        let (decisions, script_statements) = (self.decisions, self.script_statements)
            .max((other.decisions, other.script_statements));
        Self {
            decisions,
            script_statements,
            cognitive: self.cognitive.max(other.cognitive),
        }
    }
}

pub(super) struct Partition<'a> {
    pub layout: &'a str,
    pub relevant: &'a [bool],
    pub bodies: &'a [Range<usize>],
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
            self.layout,
            search.headers,
            self.bodies,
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
        let mut total = base;
        let indices: std::collections::BTreeSet<_> = owners
            .iter()
            .zip(focus)
            .zip(self.relevant)
            .filter(|((_, enabled), relevant)| **enabled && **relevant)
            .map(|((&owner, _), _)| owner)
            .collect();
        for index in indices {
            let component = Component {
                owners: &owners,
                index,
                baseline: models,
                fixed,
            };
            let best = self.component_maximum(search, component, base, measure)?;
            total.decisions += best.decisions - base.decisions;
            total.script_statements += best.script_statements - base.script_statements;
            total.cognitive += best.cognitive - base.cognitive;
        }
        Ok(total)
    }

    fn component_maximum(
        &self,
        search: &mut Search<'_>,
        component: Component<'_>,
        mut best: Totals,
        measure: &mut impl FnMut(&str) -> Result<Totals, String>,
    ) -> Result<Totals, String> {
        let can_partition = component.fixed.iter().flatten().take(32).count() < 32;
        let gate = can_partition
            .then(|| {
                self.gates.iter().find(|g| {
                    component.owners[g[0]] == component.index
                        && component.fixed[g[0]].is_none()
                        && self.splits(search, component, g)
                })
            })
            .flatten();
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
    fn splits(&self, search: &Search<'_>, component: Component<'_>, gate: &[usize]) -> bool {
        let mut fixed = component.fixed.to_vec();
        fixed[gate[0]] = Some(true);
        let split = components::components(
            self.layout,
            search.headers,
            self.bodies,
            &fixed,
            search.language == "cpp",
        );
        let mut inner = search.headers.iter().enumerate().filter_map(|(i, h)| {
            (component.owners[i] == component.index
                && fixed[i].is_none()
                && !gate.contains(&i)
                && matches!(
                    h.directive,
                    super::Directive::If(_) | super::Directive::Elif(_)
                ))
            .then_some(split[i])
        });
        inner
            .next()
            .is_some_and(|first| inner.any(|other| other != first))
    }
}
