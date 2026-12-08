mod layout;
use super::{
    factor::Totals, project, search::Paths, structure::Structure, Component, Environment,
    Projection, Search,
};
use smtlite::{Bv, Model, Solution};
use std::collections::BTreeMap;

struct Table {
    scope: usize,
    paths: Vec<Bv>,
}

pub(super) fn maximum(
    structure: &Structure,
    layout: &str,
    search: &mut Search,
    baseline: &Model,
    measure: &mut impl FnMut(&Projection) -> Result<Totals, String>,
) -> Result<Option<Totals>, String> {
    let Some(regions) = layout::regions(structure, layout, search) else {
        return Ok(None);
    };
    let count = search.headers.len();
    let owners = vec![0; count];
    let fixed = vec![None; count];
    let models = vec![baseline; count];
    let component = Component {
        owners: &owners,
        index: 0,
        fixed: &fixed,
        baseline: &models,
    };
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
    let base = measure(&view)?;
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
        let Some(cells) = enumerate(search, env, component, &pinned)? else {
            return Ok(None);
        };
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
    measure: &mut impl FnMut(&Projection) -> Result<Totals, String>,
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
            let score = measure(&view)?;
            if score.script_statements != base.script_statements {
                return Ok(None);
            }
            cc.push((constraint.clone(), score.decisions));
            cog.push((constraint, score.cognitive));
        }
        decisions.add(&cc, base.decisions);
        cognitive.add(&cog, base.cognitive);
    }
    let (Some(decisions), Some(cognitive)) = (decisions.maximum(env), cognitive.maximum(env))
    else {
        return Ok(None);
    };
    Ok(Some(Totals {
        decisions,
        cognitive,
        ..base
    }))
}

struct Plan {
    regions: layout::Regions,
    common: Vec<Option<bool>>,
}

impl Plan {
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
) -> Result<Option<Vec<Bv>>, String> {
    let mut paths = Paths::default();
    let mut cells = Vec::new();
    loop {
        search.charge_projection()?;
        let mut path = Vec::new();
        match env
            .solver
            .check_assumptions_with_budget(&paths.assumptions, 100_000)
        {
            Solution::Unknown => return Ok(None),
            Solution::Unsat => {}
            Solution::Sat(model) => {
                if project(search, env, Some(&model), &mut path, component, pinned)?.is_some() {
                    let constraint = path.iter().fold(Bv::val(1, 1), |all, term| all.and(term));
                    cells.push(constraint);
                }
            }
        }
        if !paths.advance(path) {
            return Ok(Some(cells));
        }
    }
}

struct Objective {
    value: Bv,
    lower: u64,
    upper: u64,
}

impl Objective {
    fn new(base: u64) -> Self {
        Self {
            value: Bv::val(base, 64),
            lower: base,
            upper: base,
        }
    }
    fn add(&mut self, cells: &[(Bv, u64)], base: u64) {
        let mut delta = Bv::val(0, 64);
        let mut best = base;
        for (constraint, score) in cells {
            if *score != base {
                delta = Bv::ite(constraint, &Bv::val(score.wrapping_sub(base), 64), &delta);
            }
            best = best.max(*score);
        }
        self.value = self.value.add(&delta);
        self.upper += best - base;
    }
    fn maximum(self, env: &Environment) -> Option<u64> {
        let (mut lo, mut hi) = (self.lower, self.upper);
        while lo < hi {
            let mid = lo + (hi - lo).div_ceil(2);
            match env
                .solver
                .check_assumptions_with_budget(&[self.value.uge(&Bv::val(mid, 64))], 100_000)
            {
                Solution::Unknown => return None,
                Solution::Sat(_) => lo = mid,
                Solution::Unsat => hi = mid - 1,
            }
        }
        Some(lo)
    }
}
