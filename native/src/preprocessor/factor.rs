mod shared;
mod statements;
use super::{components, Component, Search};
use smtlite::Model;

pub(crate) struct Scores {
    pub totals: Totals,
    pub functions: Vec<((usize, Option<String>), u64, u64)>,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Totals {
    pub decisions: u64,
    pub script_statements: i64,
    pub cognitive: u64,
}

impl Totals {
    pub(super) fn max(self, other: Self) -> Self {
        let (decisions, script_statements) = (self.decisions, self.script_statements)
            .max((other.decisions, other.script_statements));
        Self {
            decisions,
            script_statements,
            cognitive: self.cognitive.max(other.cognitive),
        }
    }
}

pub(super) fn prove(
    structure: &super::structure::Structure,
    search: &mut Search,
    baseline: &Model,
    fixed: &[Option<bool>],
    measure: &mut impl FnMut(&super::Projection, bool) -> Result<Scores, String>,
) -> Result<Totals, String> {
    let models = vec![baseline; fixed.len()];
    let focus = vec![true; fixed.len()];
    let budget = search.remaining;
    let mut partition = Partition {
        structure,
        prefer_splits: false,
    };
    let result = partition.maximize(search, fixed, &models, &focus, measure);
    if result
        .as_ref()
        .is_err_and(|error| error == super::WORK_LIMIT)
        && search.used_regions
    {
        search.remaining = budget;
        search.held.clear();
        partition.prefer_splits = true;
        return partition.maximize(search, fixed, &models, &focus, measure);
    }
    result
}

#[derive(Clone, Copy)]
pub(super) enum Split<'a> {
    Symbols(&'a [String]),
    Arms(&'a [usize]),
    Residual(&'a [&'a [usize]]),
}

struct Partition<'a> {
    structure: &'a super::structure::Structure,
    prefer_splits: bool,
}

impl Partition<'_> {
    pub fn maximize(
        &self,
        search: &mut Search<'_>,
        fixed: &[Option<bool>],
        models: &[&Model],
        focus: &[bool],
        measure: &mut impl FnMut(&super::Projection, bool) -> Result<Scores, String>,
    ) -> Result<Totals, String> {
        let owners = if self.structure.complete {
            components::components(
                search.headers,
                &self.structure.scopes,
                fixed,
                search.language,
                &search.live,
                &search.held,
            )
        } else {
            vec![0; search.headers.len()]
        };
        let root = Component {
            owners: &owners,
            index: owners[0],
            baseline: models,
            fixed,
        };
        let mut base = Totals::default();
        search
            .explore(root, true, |source| {
                base = measure(source, false)?.totals;
                Ok(true)
            })?
            .ok_or("infeasible preprocessor baseline")?;
        let mut total = base;
        let indices: std::collections::BTreeSet<_> = owners
            .iter()
            .zip(focus)
            .zip(&self.structure.relevant)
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
        measure: &mut impl FnMut(&super::Projection, bool) -> Result<Scores, String>,
    ) -> Result<Totals, String> {
        if let Some(total) = statements::maximum(self.structure, search, component, best, measure)?
        {
            return Ok(total);
        }
        let separator = shared::separator(self.structure, search, component);
        let can_partition = component.fixed.iter().flatten().take(32).count() < 32;
        let gate = can_partition
            .then(|| self.gate(search, component))
            .flatten();
        let residual = can_partition
            .then(|| statements::residual(self.structure, search, component))
            .flatten();
        let candidates = [
            separator.as_deref().map(Split::Symbols),
            gate.map(Split::Arms),
            residual.as_deref().map(Split::Residual),
        ];
        let split = super::scoped::choose_split(self.structure, search, component, &candidates);
        if !self.prefer_splits || split.is_none() {
            let budget = search.remaining;
            match super::scoped::maximum(self.structure, search, component, split, measure) {
                Ok(Some(total)) => return Ok(total),
                Ok(None) => {}
                Err(error) if self.prefer_splits && error == super::WORK_LIMIT => {
                    search.remaining = budget
                }
                Err(error) => return Err(error),
            }
        }
        if let Some(Split::Symbols(symbols)) = split {
            let symbol = &symbols[0];
            for value in [false, true] {
                search.held.insert(symbol.clone(), value);
                best = best.max(
                    self.conditioned(search, component, measure)?
                        .unwrap_or_default(),
                );
            }
            search.held.remove(symbol);
            return Ok(best);
        }
        let tests = match split {
            Some(Split::Residual(groups)) => Some(groups[0]),
            Some(Split::Arms(tests)) => Some(tests),
            _ => None,
        };
        let Some(tests) = tests else {
            search.explore(component, true, |source| {
                best = best.max(measure(source, false)?.totals);
                Ok(false)
            })?;
            return Ok(best);
        };
        for arm in 0..=tests.len() {
            let mut choices = component.fixed.to_vec();
            for (j, &test) in tests.iter().enumerate() {
                choices[test] = Some(j == arm);
            }
            let alternative = Component {
                fixed: &choices,
                ..component
            };
            if let Some(score) = self.conditioned(search, alternative, measure)? {
                best = best.max(score);
            }
        }
        Ok(best)
    }
    fn conditioned(
        &self,
        search: &mut Search,
        component: Component,
        measure: &mut impl FnMut(&super::Projection, bool) -> Result<Scores, String>,
    ) -> Result<Option<Totals>, String> {
        let Some((unchanged, assignment)) = self.feasible_assignment(search, component)? else {
            return Ok(None);
        };
        let members: Vec<_> = component
            .owners
            .iter()
            .map(|&o| o == component.index)
            .collect();
        let selected: Vec<_> = component
            .baseline
            .iter()
            .zip(&members)
            .map(|(&old, &inside)| {
                if inside && !unchanged {
                    &assignment
                } else {
                    old
                }
            })
            .collect();
        self.maximize(search, component.fixed, &selected, &members, measure)
            .map(Some)
    }
    fn feasible_assignment(
        &self,
        search: &mut Search,
        component: Component,
    ) -> Result<Option<(bool, Model)>, String> {
        let needed = super::dependencies::required(search.headers, self.structure, |i| {
            component.fixed[i].is_some()
        });
        if needed == search.live {
            return search.explore(component, true, |_| Ok(true));
        }
        let all = std::mem::replace(&mut search.live, needed);
        let seed = search.explore(component, true, |_| Ok(true));
        search.live = all;
        let Some((unchanged, model)) = seed? else {
            return Ok(None);
        };
        let mut env = super::Environment::new(search.language, &search.held)?;
        search.charge_projection()?;
        if super::project(
            search,
            &mut env,
            (!unchanged).then_some(&model),
            &mut Vec::new(),
            component,
            &[],
        )?
        .is_some()
        {
            return Ok(Some((unchanged, model)));
        }
        search.explore(component, true, |_| Ok(true))
    }
    fn gate(&self, search: &Search<'_>, component: Component<'_>) -> Option<&[usize]> {
        for &id in &self.structure.gates {
            let group = &self.structure.groups[id];
            let opener = group.tests[0];
            if !search.live[opener]
                || component.owners[opener] != component.index
                || component.fixed[opener].is_some()
            {
                continue;
            }
            let ancestors = self.unfixed_ancestors(id, component);
            let Some(&outer) = ancestors.last() else {
                continue;
            };
            let mut fixed = component.fixed.to_vec();
            for a in ancestors {
                fixed[self.structure.groups[a].tests[0]] = Some(true);
            }
            let split = components::components(
                search.headers,
                &self.structure.scopes,
                &fixed,
                search.language,
                &search.live,
                &search.held,
            );
            let mut children = (opener + 1..group.end)
                .filter(|&i| {
                    search.live[i]
                        && component.owners[i] == component.index
                        && matches!(search.headers[i].directive, super::Directive::If(_))
                        && component.fixed[i].is_none()
                })
                .map(|i| split[i]);
            if children
                .next()
                .is_some_and(|first| children.any(|owner| owner != first))
            {
                return Some(&self.structure.groups[outer].tests);
            }
        }
        None
    }
    fn unfixed_ancestors(&self, id: usize, component: Component<'_>) -> Vec<usize> {
        let mut ancestors = Vec::new();
        let mut candidate = Some(id);
        while let Some(next) = candidate {
            let g = &self.structure.groups[next];
            if component.fixed[g.tests[0]].is_some() {
                break;
            }
            if self.structure.gates.binary_search(&next).is_err() {
                ancestors.clear();
                break;
            }
            ancestors.push(next);
            candidate = g.parent;
        }
        ancestors
    }
}
