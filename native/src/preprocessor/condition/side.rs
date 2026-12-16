use smtlite::{Bv, Model, Solver};
use std::collections::{BTreeMap, BTreeSet};

const MAX_SMALL: u64 = (1u64 << 28) - 1;

pub(super) struct SideConstraint {
    pub(super) vars: Vec<usize>,
    pub(super) watch_vars: Vec<usize>,
    pub(super) divrem: Option<(u64, Bv, Bv)>,
    pub(super) constraints: Vec<Bv>,
}

pub(super) struct SideStore {
    lazy: bool,
    next_id: usize,
    var_names: Vec<String>,
    divrem_cache: Vec<(Bv, Bv, u64, Bv, Bv)>,
    constraints: Vec<SideConstraint>,
}

impl SideStore {
    pub(super) fn new(lazy: bool) -> Self {
        Self {
            lazy,
            next_id: 0,
            var_names: Vec::new(),
            divrem_cache: Vec::new(),
            constraints: Vec::new(),
        }
    }

    pub(super) fn new_var(&mut self, solver: &mut Solver, name: String, width: u32) -> Bv {
        let bv = solver.var(&name, width);
        self.var_names.push(name);
        bv
    }

    pub(super) fn len(&self) -> usize {
        self.constraints.len()
    }

    pub(super) fn add(&mut self, solver: &mut Solver, entry: SideConstraint) {
        if self.lazy {
            self.constraints.push(entry);
        } else {
            for c in entry.constraints {
                solver.assert(c);
            }
        }
    }

    pub(super) fn relevant_indices(&self, roots: &[Bv]) -> Vec<usize> {
        if self.constraints.is_empty() {
            return Vec::new();
        }
        let mut needed: BTreeSet<usize> = roots.iter().flat_map(Bv::var_ids).collect();
        let mut added = vec![false; self.constraints.len()];
        let mut indices = Vec::new();
        loop {
            let mut progress = false;
            for (i, sc) in self.constraints.iter().enumerate() {
                if added[i] || !sc.vars.iter().any(|v| needed.contains(v)) {
                    continue;
                }
                added[i] = true;
                progress = true;
                indices.push(i);
                for c in &sc.constraints {
                    needed.extend(c.var_ids());
                }
            }
            if !progress {
                break;
            }
        }
        indices
    }

    pub(super) fn small_nonneg_assumptions(
        &self,
        inputs: &BTreeMap<String, Bv>,
        roots: &[Bv],
        zero_rem: bool,
    ) -> Vec<Bv> {
        let relevant = self.relevant_indices(roots);
        let vars = self.referenced_vars(roots, &relevant);
        let mut assumptions = input_nonneg_assumptions(inputs, &vars);
        self.append_divrem_bounds(&relevant, zero_rem, &mut assumptions);
        assumptions
    }

    pub(super) fn refine(
        &self,
        relevant: &[usize],
        included: &mut [bool],
        model: &Model,
    ) -> Vec<Bv> {
        let by_watch = self.collect_matching(relevant, included, |sc| {
            sc.watch_vars.is_empty() || self.any_nonzero(&sc.watch_vars, model)
        });
        if !by_watch.is_empty() {
            return by_watch;
        }
        let by_vars =
            self.collect_matching(relevant, included, |sc| self.any_nonzero(&sc.vars, model));
        if !by_vars.is_empty() {
            return by_vars;
        }
        self.collect_matching(relevant, included, |_| true)
    }

    pub(super) fn divrem_const(
        &mut self,
        solver: &mut Solver,
        a: &Bv,
        c: u64,
        unsigned: &Bv,
    ) -> (Bv, Bv) {
        if c == 1 {
            return (a.clone(), Bv::val(0, 64));
        }
        if let Some((_, _, _, q, r)) = self.divrem_cache.iter().find(|(ca, cu, cc, _, _)| {
            *cc == c
                && ca.ptr_eq(a)
                && (cu.ptr_eq(unsigned)
                    || (cu.as_const().is_some() && cu.as_const() == unsigned.as_const()))
        }) {
            return (q.clone(), r.clone());
        }
        let (q, r) = if unsigned.as_const() == Some(1) {
            self.udivrem_const(solver, a, c)
        } else {
            let is_neg = if unsigned.as_const() == Some(0) {
                a.extract(63, 63)
            } else {
                unsigned.not().and(&a.extract(63, 63))
            };
            let mag = Bv::ite(&is_neg, &a.neg(), a);
            let (q_mag, r_mag) = self.udivrem_const(solver, &mag, c);
            (
                Bv::ite(&is_neg, &q_mag.neg(), &q_mag),
                Bv::ite(&is_neg, &r_mag.neg(), &r_mag),
            )
        };
        self.divrem_cache
            .push((a.clone(), unsigned.clone(), c, q.clone(), r.clone()));
        (q, r)
    }

    fn udivrem_const(&mut self, solver: &mut Solver, a: &Bv, c: u64) -> (Bv, Bv) {
        if c == 1 {
            return (a.clone(), Bv::val(0, 64));
        }
        if c.is_power_of_two() {
            return (a.lshr(c.trailing_zeros()), a.and(&Bv::val(c - 1, 64)));
        }
        let id = self.next_id;
        self.next_id += 1;
        let q = self.new_var(solver, format!("udiv_q {id}"), 64);
        let r = self.new_var(solver, format!("udiv_r {id}"), 64);
        let mut vars = q.var_ids();
        vars.extend(r.var_ids());
        let prod = mul_const(&q, c);
        let sum = prod.add(&r);
        let constraints = vec![
            r.ult(&Bv::val(c, 64)),
            q.ule(&Bv::val(u64::MAX / c, 64)),
            sum.uge(&prod),
            sum.eq(a),
        ];
        self.add(
            solver,
            SideConstraint {
                vars,
                watch_vars: a.var_ids(),
                divrem: Some((c, q.clone(), r.clone())),
                constraints,
            },
        );
        (q, r)
    }

    fn referenced_vars(&self, roots: &[Bv], relevant: &[usize]) -> BTreeSet<usize> {
        let mut vars: BTreeSet<usize> = roots.iter().flat_map(Bv::var_ids).collect();
        for &i in relevant {
            for c in &self.constraints[i].constraints {
                vars.extend(c.var_ids());
            }
        }
        vars
    }

    fn append_divrem_bounds(&self, relevant: &[usize], zero_rem: bool, out: &mut Vec<Bv>) {
        for &i in relevant {
            let Some((c, ref q, ref r)) = self.constraints[i].divrem else {
                continue;
            };
            let q_bits = (64 - (MAX_SMALL / c).leading_zeros()).clamp(1, 63);
            out.push(q.extract(63, q_bits).eq(&Bv::val(0, 64 - q_bits)));
            if zero_rem {
                out.push(r.eq(&Bv::val(0, 64)));
            } else {
                let r_bits = (64 - (c - 1).leading_zeros()).clamp(1, 63);
                out.push(r.extract(63, r_bits).eq(&Bv::val(0, 64 - r_bits)));
            }
        }
    }

    fn any_nonzero(&self, ids: &[usize], model: &Model) -> bool {
        ids.iter()
            .any(|&id| model.get(&self.var_names[id]).unwrap_or(0) != 0)
    }

    fn collect_matching(
        &self,
        relevant: &[usize],
        included: &mut [bool],
        mut matches: impl FnMut(&SideConstraint) -> bool,
    ) -> Vec<Bv> {
        let mut out = Vec::new();
        for &i in relevant {
            if !included[i] && matches(&self.constraints[i]) {
                included[i] = true;
                out.extend(self.constraints[i].constraints.iter().cloned());
            }
        }
        out
    }
}

fn input_nonneg_assumptions(inputs: &BTreeMap<String, Bv>, vars: &BTreeSet<usize>) -> Vec<Bv> {
    let mut assumptions = Vec::new();
    for (name, bv) in inputs {
        if !bv.var_ids().iter().any(|id| vars.contains(id)) {
            continue;
        }
        if bv.width() == 64 {
            assumptions.push(bv.extract(63, 28).eq(&Bv::val(0, 36)));
        } else if name.starts_with("unsigned ") {
            assumptions.push(bv.eq(&Bv::val(0, 1)));
        }
    }
    assumptions
}

pub(super) fn divide_or_rem(
    op: &str,
    a: &Bv,
    b: &Bv,
    unsigned: &Bv,
    solver: &mut Solver,
    side: &mut SideStore,
) -> Bv {
    if let (None, Some(c)) = (a.as_const(), b.as_const()) {
        if c > 0 && (c <= i64::MAX as u64 || unsigned.as_const() == Some(1)) {
            let (q, r) = side.divrem_const(solver, a, c, unsigned);
            return if op == "/" { q } else { r };
        }
    }
    if op == "/" {
        Bv::ite(unsigned, &a.udiv(b), &a.sdiv(b))
    } else {
        Bv::ite(unsigned, &a.urem(b), &a.srem(b))
    }
}

pub(super) fn mul_const(x: &Bv, c: u64) -> Bv {
    if c == 0 {
        return Bv::val(0, 64);
    }
    if c == 1 {
        return x.clone();
    }
    let neg = c.wrapping_neg();
    if neg.count_ones() < c.count_ones() {
        return mul_const(x, neg).neg();
    }
    let mut terms: Vec<Bv> = (0..64u32)
        .filter(|&bit| (c >> bit) & 1 != 0)
        .map(|bit| if bit == 0 { x.clone() } else { x.shl(bit) })
        .collect();
    while terms.len() > 1 {
        let mut next = Vec::with_capacity(terms.len().div_ceil(2));
        let mut iter = terms.into_iter();
        while let Some(a) = iter.next() {
            next.push(match iter.next() {
                Some(b) => a.add(&b),
                None => a,
            });
        }
        terms = next;
    }
    terms.pop().unwrap()
}

pub(super) fn ite_bv(cond: &Bv, yes: &Bv, no: &Bv) -> Bv {
    if yes.ptr_eq(no) || (yes.as_const().is_some() && yes.as_const() == no.as_const()) {
        return yes.clone();
    }
    Bv::ite(cond, yes, no)
}

pub(super) fn ite_bit(cond: &Bv, yes: &Bv, no: &Bv) -> Bv {
    if yes.ptr_eq(no) || (yes.as_const().is_some() && yes.as_const() == no.as_const()) {
        return yes.clone();
    }
    if cond.ptr_eq(yes) && no.as_const() == Some(1) {
        return Bv::val(1, 1);
    }
    if cond.ptr_eq(no) && yes.as_const() == Some(0) {
        return Bv::val(0, 1);
    }
    match (yes.as_const(), no.as_const()) {
        (Some(1), Some(0)) => cond.clone(),
        (Some(0), Some(1)) => cond.not(),
        _ => Bv::ite(cond, yes, no),
    }
}
