use super::super::{components, structure::Structure, Component, Projection, Search};
use super::Totals;
use std::collections::BTreeSet;

pub(super) fn maximum(
    layout: &Structure,
    search: &mut Search,
    component: Component,
    base: Totals,
    measure: &mut impl FnMut(&Projection) -> Result<Totals, String>,
) -> Result<Option<Totals>, String> {
    let Some(tests) = siblings(layout, search, component) else {
        return Ok(None);
    };
    let mut owners = components::components(
        search.headers,
        &[],
        component.fixed,
        search.language,
        &search.live,
        &search.held,
    );
    for (owner, &original) in owners.iter_mut().zip(component.owners) {
        if original != component.index {
            *owner = usize::MAX;
        }
    }
    let indices: BTreeSet<_> = tests.iter().map(|&i| owners[i]).collect();
    if indices.len() < 2 {
        return Ok(None);
    }
    let headers = search.headers;
    let mut cyclomatic = component.fixed.to_vec();
    let mut cognitive = cyclomatic.clone();
    for index in indices {
        let piece = Component {
            owners: &owners,
            index,
            ..component
        };
        let positions: Vec<_> = tests
            .iter()
            .copied()
            .filter(|&i| owners[i] == index)
            .map(|i| (i, headers[i].range.start))
            .collect();
        let mut best = None;
        search.explore(piece, true, |view| {
            let score = measure(view)?;
            let (cc, cog) = best.get_or_insert((0, 0));
            record(score.decisions, cc, &mut cyclomatic, &positions, view);
            record(score.cognitive, cog, &mut cognitive, &positions, view);
            Ok(false)
        })?;
        if best.is_none() {
            return Ok(None);
        }
    }
    combined(search, component, base, measure, &cyclomatic, &cognitive)
}

fn record(
    score: u64,
    best: &mut u64,
    witness: &mut [Option<bool>],
    positions: &[(usize, usize)],
    view: &Projection,
) {
    if score < *best {
        return;
    }
    *best = score;
    for &(i, offset) in positions {
        witness[i] = view
            .conditions
            .binary_search_by_key(&offset, |e| e.0)
            .ok()
            .map(|j| view.conditions[j].1);
    }
}

fn combined(
    search: &mut Search,
    component: Component,
    base: Totals,
    measure: &mut impl FnMut(&Projection) -> Result<Totals, String>,
    cyclomatic: &[Option<bool>],
    cognitive: &[Option<bool>],
) -> Result<Option<Totals>, String> {
    let mut total = base;
    for choices in [cyclomatic, cognitive] {
        if search
            .explore(
                Component {
                    fixed: choices,
                    ..component
                },
                true,
                |view| {
                    total = total.max(measure(view)?);
                    Ok(true)
                },
            )?
            .is_none()
        {
            return Ok(None);
        }
        if cyclomatic == cognitive {
            break;
        }
    }
    Ok(Some(total))
}

fn siblings(layout: &Structure, search: &Search, component: Component) -> Option<Vec<usize>> {
    if !layout.complete {
        return None;
    }

    let mut tests = Vec::new();
    let mut function = None;
    for group in active_groups(layout, search, component) {
        let enclosing = &group.statements.as_ref()?.function;
        if function
            .replace(enclosing)
            .is_some_and(|old| old != enclosing)
        {
            return None;
        }

        tests.extend(group.tests.iter().copied());
    }
    (tests.len() > 1).then_some(tests)
}

pub(super) fn residual<'a>(
    layout: &'a Structure,
    search: &Search,
    component: Component,
) -> Option<&'a [usize]> {
    if !layout.complete {
        return None;
    }
    let mut complete = 0;
    let mut residual = None;
    for group in active_groups(layout, search, component) {
        if group.statements.is_some() {
            complete += 1;
        } else if residual.is_none() {
            residual = Some(group.tests.as_slice());
        }
    }
    residual.filter(|_| complete > 1)
}

fn active_groups<'a, 's>(
    layout: &'a Structure,
    search: &'s Search,
    component: Component<'s>,
) -> impl Iterator<Item = &'a super::super::structure::Group> + 's
where
    'a: 's,
{
    layout.groups.iter().filter(move |group| {
        let first = group.tests[0];
        search.live[first]
            && component.owners[first] == component.index
            && component.fixed[first].is_none()
    })
}
