mod choices;
mod layout;
use super::{
    factor::{Split, Totals},
    project,
    search::Paths,
    structure::Structure,
    Component, Environment, Projection, Search,
};
pub(super) use layout::choose_split;
use smtlite::{Bv, Model, Solution};
use std::collections::BTreeMap;

struct Table {
    scope: usize,
    paths: Vec<Bv>,
}

pub(super) fn maximum(
    structure: &Structure,
    search: &mut Search,
    component: Component,
    split: Option<Split>,
    measure: &mut impl FnMut(&Projection, bool) -> Result<super::factor::Scores, String>,
) -> Result<Option<Totals>, String> {
    let Some(regions) = layout::regions(structure, search, component, split) else {
        return Ok(None);
    };
    search.used_regions = true;
    let Some(index) = component.owners.iter().position(|o| *o == component.index) else {
        return Ok(None);
    };
    let baseline = component.baseline[index];
    if regions.shared.is_empty() {
        return maximum_for(search, baseline, component, &regions, measure);
    }
    let Some(choices) = choices::shared(search, component, &regions)? else {
        return Ok(None);
    };
    let mut best: Option<Totals> = None;
    for (fixed, seed) in choices {
        let seeds: Vec<_> = component
            .owners
            .iter()
            .zip(component.baseline)
            .map(|(&owner, &old)| if owner == component.index { &seed } else { old })
            .collect();
        let part = Component {
            fixed: &fixed,
            baseline: &seeds,
            ..component
        };
        let Some((unchanged, model)) = search.explore(part, true, |_| Ok(true))? else {
            continue;
        };
        let witness = if unchanged { &seed } else { &model };
        let Some(score) = maximum_for(search, witness, part, &regions, measure)? else {
            return Ok(None);
        };
        best = Some(best.unwrap_or_default().max(score));
    }
    Ok(best)
}

fn maximum_for(
    search: &mut Search,
    baseline: &Model,
    component: Component,
    regions: &layout::Regions,
    measure: &mut impl FnMut(&Projection, bool) -> Result<super::factor::Scores, String>,
) -> Result<Option<Totals>, String> {
    let mut env = Environment::new(search.language, &search.held)?;
    let view = project(
        search,
        &mut env,
        Some(baseline),
        &mut Vec::new(),
        component,
        &[],
    )?;
    let Some(view) = view else { return Ok(None) };
    let base = measure(&view, false)?.totals;
    let conditions: BTreeMap<_, _> = view.conditions.into_iter().collect();
    let common: Vec<_> = regions
        .owners
        .iter()
        .zip(search.headers)
        .map(|(scope, h)| scope.map(|_| conditions.get(&h.range.start).copied().unwrap_or(false)))
        .collect();
    let plan = Plan { regions, common };
    let Some(tables) = tables(search, &mut env, component, &plan)? else {
        return Ok(None);
    };
    score_tables(search, &mut env, component, (&plan, tables), base, measure)
}

fn tables(
    search: &mut Search,
    env: &mut Environment,
    component: Component,
    plan: &Plan,
) -> Result<Option<Vec<Table>>, String> {
    let mut tables = Vec::new();
    for &scope in &plan.regions.indices {
        let pinned = plan.pin_others(scope);
        let mut cells = Vec::new();
        if !enumerate(search, env, component, &pinned, |_, path, _| {
            cells.push(path.iter().fold(Bv::val(1, 1), |all, term| all.and(term)));
        })? {
            return Ok(None);
        }
        tables.push(Table {
            scope,
            paths: cells,
        });
    }
    for table in &tables {
        let valid = table
            .paths
            .iter()
            .fold(Bv::val(0, 1), |either, cell| either.or(cell));
        env.solver.assert(valid);
    }
    Ok(Some(tables))
}

fn score_tables(
    search: &Search,
    env: &mut Environment,
    component: Component,
    (plan, tables): (&Plan, Vec<Table>),
    base: Totals,
    measure: &mut impl FnMut(&Projection, bool) -> Result<super::factor::Scores, String>,
) -> Result<Option<Totals>, String> {
    let mut decisions = Objective::new(base.decisions);
    let mut cognitive = Objective::new(base.cognitive);
    for Table { scope, paths } in tables {
        let pinned = plan.pin_others(scope);
        let mut cc = Vec::new();
        let mut cog = Vec::new();
        for constraint in paths {
            let model = match env
                .solver
                .check_assumptions_with_budget(std::slice::from_ref(&constraint), 100_000)
            {
                Solution::Unsat => continue,
                Solution::Unknown => return Ok(None),
                Solution::Sat(model) => model,
            };
            let Some(view) = project(
                search,
                env,
                Some(&model),
                &mut Vec::new(),
                component,
                &pinned,
            )?
            else {
                return Ok(None);
            };
            let score = measure(&view, false)?.totals;
            if score.script_statements != base.script_statements {
                return Ok(None);
            }
            cc.push((constraint.clone(), score.decisions));
            cog.push((constraint, score.cognitive));
        }
        decisions.add(cc);
        cognitive.add(cog);
    }
    let Some(decisions) = decisions.maximum(env) else {
        return Ok(None);
    };
    let Some(cognitive) = cognitive.maximum(env) else {
        return Ok(None);
    };
    Ok(Some(Totals {
        decisions,
        cognitive,
        ..base
    }))
}

struct Plan<'a> {
    regions: &'a layout::Regions,
    common: Vec<Option<bool>>,
}

impl Plan<'_> {
    fn pin_others(&self, scope: usize) -> Vec<Option<bool>> {
        self.common
            .iter()
            .zip(&self.regions.owners)
            .map(|(choice, owner)| if *owner == Some(scope) { None } else { *choice })
            .collect()
    }
}

fn enumerate(
    search: &mut Search,
    env: &mut Environment,
    component: Component,
    pinned: &[Option<bool>],
    mut visit: impl FnMut(Projection, &[Bv], Model),
) -> Result<bool, String> {
    let mut paths = Paths::default();
    loop {
        search.charge_projection()?;
        let mut path = Vec::new();
        match env
            .solver
            .check_assumptions_with_budget(&paths.assumptions, 100_000)
        {
            Solution::Unknown => return Ok(false),
            Solution::Unsat => {}
            Solution::Sat(model) => {
                if let Some(view) =
                    project(search, env, Some(&model), &mut path, component, pinned)?
                {
                    visit(view, &path, model);
                }
            }
        }
        if !paths.advance(path) {
            return Ok(true);
        }
    }
}

struct Objective {
    base: u64,
    upper: u64,
    regions: Vec<BTreeMap<u64, Bv>>,
}

impl Objective {
    fn new(base: u64) -> Self {
        Self {
            base,
            upper: base,
            regions: Vec::new(),
        }
    }

    fn add(&mut self, cells: Vec<(Bv, u64)>) {
        let mut scores = BTreeMap::<u64, Bv>::new();
        let mut best = self.base;
        for (constraint, score) in cells {
            best = best.max(score);
            scores
                .entry(score)
                .and_modify(|old| *old = old.or(&constraint))
                .or_insert(constraint);
        }
        self.upper += best - self.base;
        if scores.len() != 1 || !scores.contains_key(&self.base) {
            self.regions.push(scores);
        }
    }

    fn maximum(self, env: &Environment) -> Option<u64> {
        let (mut lo, mut hi) = (self.base, self.upper);
        if lo == hi {
            return Some(lo);
        }
        if let Some(best) = self.maximum_from_scores(env) {
            return Some(best);
        }
        let width = u64::BITS - hi.leading_zeros();
        let mut value = Bv::val(self.base, width);
        for region in self.regions {
            let mut delta = Bv::val(0, width);
            for (score, predicate) in region {
                if score == self.base {
                    continue;
                }
                delta = Bv::ite(
                    &predicate,
                    &Bv::val(score.wrapping_sub(self.base), width),
                    &delta,
                );
            }
            value = value.add(&delta);
        }
        while lo < hi {
            let mid = lo + (hi - lo).div_ceil(2);
            match env
                .solver
                .check_assumptions_with_budget(&[value.uge(&Bv::val(mid, width))], 100_000)
            {
                Solution::Unknown => return None,
                Solution::Sat(_) => lo = mid,
                Solution::Unsat => hi = mid - 1,
            }
        }
        Some(lo)
    }
    fn maximum_from_scores(&self, env: &Environment) -> Option<u64> {
        let mut paths = vec![(i128::from(self.base), Bv::val(1, 1))];
        for region in &self.regions {
            if paths.len().saturating_mul(region.len()) > 128 {
                return None;
            }
            let mut next = Vec::new();
            for (total, path) in paths {
                for (&score, condition) in region {
                    next.push((
                        total + i128::from(score) - i128::from(self.base),
                        path.and(condition),
                    ));
                }
            }
            paths = next;
        }
        paths.sort_unstable_by_key(|(score, _)| std::cmp::Reverse(*score));
        for (score, path) in paths {
            if score <= i128::from(self.base) {
                break;
            }
            match env.solver.check_assumptions_with_budget(&[path], 2048) {
                Solution::Sat(_) => return u64::try_from(score).ok(),
                Solution::Unsat => {}
                Solution::Unknown => return None,
            }
        }
        Some(self.base)
    }
}
