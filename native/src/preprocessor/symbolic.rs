mod eval;
mod state;

use super::condition::Environment;
use super::{solve_all_tiers, Directives, SOLVER_TIERS};
use smtlite::{Bv, Model, Solution};
use std::cell::Cell;
use std::collections::BTreeMap;

pub(super) struct SymbolicComponent {
    env: Environment,
    feasible: Vec<Bv>,
    arm_active: BTreeMap<usize, Bv>,
    fall_through: BTreeMap<usize, Bv>,
}

pub(super) enum QueryResult<T> {
    Found(Model, T),
    Unsat,
    Fallback,
}

impl SymbolicComponent {
    pub(super) fn build(
        directives: &Directives<'_>,
        owners: &[usize],
        component: usize,
    ) -> Result<Option<Self>, String> {
        let mut env = Environment::new_symbolic(directives.language)?;
        let Some(built) = eval::build_component(directives, owners, component, &mut env)? else {
            return Ok(None);
        };
        Ok(Some(Self {
            env,
            feasible: built.feasible,
            arm_active: built.arm_active,
            fall_through: built.fall_through,
        }))
    }

    pub(super) fn is_unconstrained(&self) -> bool {
        self.feasible.is_empty()
    }

    pub(super) fn baseline(
        &self,
        budget: &Cell<usize>,
        verify: impl FnMut(&Model) -> Result<Option<()>, String>,
    ) -> Result<QueryResult<()>, String> {
        self.query_with(&[], budget, verify)
    }

    pub(super) fn activate<T>(
        &self,
        fixed: &[Option<bool>],
        budget: &Cell<usize>,
        verify: impl FnMut(&Model) -> Result<Option<T>, String>,
    ) -> Result<QueryResult<T>, String> {
        let mut active = Vec::new();
        for (header, decision) in fixed.iter().enumerate() {
            if *decision != Some(true) {
                continue;
            }
            let Some(cond) = self.arm_active.get(&header) else {
                return Ok(QueryResult::Unsat);
            };
            if cond.as_const() == Some(0) {
                return Ok(QueryResult::Unsat);
            }
            active.push(cond.clone());
        }
        self.query_with(&active, budget, verify)
    }

    pub(super) fn fall_through<T>(
        &self,
        end: usize,
        budget: &Cell<usize>,
        verify: impl FnMut(&Model) -> Result<Option<T>, String>,
    ) -> Result<QueryResult<T>, String> {
        let Some(cond) = self.fall_through.get(&end) else {
            return Ok(QueryResult::Unsat);
        };
        if cond.as_const() == Some(0) {
            return Ok(QueryResult::Unsat);
        }
        self.query_with(std::slice::from_ref(cond), budget, verify)
    }

    fn query_with<T>(
        &self,
        assumptions: &[Bv],
        budget: &Cell<usize>,
        mut verify: impl FnMut(&Model) -> Result<Option<T>, String>,
    ) -> Result<QueryResult<T>, String> {
        let mut base: Vec<Bv> = self.feasible.clone();
        base.extend(assumptions.iter().cloned());
        let relevant = self.env.relevant_side_indices(&base);
        if !relevant.is_empty() {
            for zero_rem in [true, false] {
                let mut fast = base.clone();
                fast.extend(self.env.small_nonneg_assumptions(&base, zero_rem));
                if let QueryResult::Found(model, verified) =
                    self.solve_cegar(fast, &relevant, budget, true, &mut verify)?
                {
                    return Ok(QueryResult::Found(model, verified));
                }
            }
        }
        self.solve_cegar(base, &relevant, budget, false, &mut verify)
    }

    fn solve_cegar<T>(
        &self,
        mut constraints: Vec<Bv>,
        relevant: &[usize],
        budget: &Cell<usize>,
        fast_only: bool,
        verify: &mut impl FnMut(&Model) -> Result<Option<T>, String>,
    ) -> Result<QueryResult<T>, String> {
        let mut included = vec![false; self.env.side_constraints_count()];
        loop {
            let answer = self.solve_step(&constraints, budget, fast_only)?;
            match answer {
                Solution::Unsat => return Ok(QueryResult::Unsat),
                Solution::Unknown => return Ok(QueryResult::Fallback),
                Solution::Sat(model) => {
                    if let Some(verified) = verify(&model)? {
                        return Ok(QueryResult::Found(model, verified));
                    }
                    let added = self
                        .env
                        .refine_side_constraints(relevant, &mut included, &model);
                    if added.is_empty() {
                        return Ok(QueryResult::Fallback);
                    }
                    constraints.extend(added);
                }
            }
        }
    }

    fn solve_step(
        &self,
        constraints: &[Bv],
        budget: &Cell<usize>,
        fast_only: bool,
    ) -> Result<Solution, String> {
        let tiers: &[u64] = if fast_only {
            &[1_000, 10_000]
        } else {
            &SOLVER_TIERS
        };
        solve_all_tiers(&self.env.solver, constraints, tiers, budget)
    }
}
