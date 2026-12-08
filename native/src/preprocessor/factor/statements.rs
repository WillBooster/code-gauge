use super::super::{components, structure::Structure, Component, Projection, Search};
use super::Totals;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

type FunctionKey = (usize, Option<String>);
type Choices = Rc<Vec<(usize, Option<bool>)>>;

pub(super) fn maximum(
    layout: &Structure,
    search: &mut Search,
    component: Component,
    base: Totals,
    measure: &mut impl FnMut(&Projection, bool) -> Result<super::Scores, String>,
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
    let mut cc = component.fixed.to_vec();
    let mut cog = cc.clone();
    let mut overrides: BTreeMap<(FunctionKey, bool), Vec<Choices>> = BTreeMap::new();
    let mut enclosing = None;
    let several_functions = active_groups(layout, search, component).any(|g| {
        let Some(current) = g.statements.as_ref().map(|s| &s.function) else {
            return false;
        };
        enclosing.replace(current).is_some_and(|old| old != current)
    });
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
        let (file, functions) =
            measure_piece(search, piece, &positions, several_functions, measure)?;
        let [Some(file_cc), Some(file_cog)] = file.map(|best| best.choices) else {
            return Ok(None);
        };
        assign(&mut cc, &file_cc);
        assign(&mut cog, &file_cog);
        for (key, best) in functions {
            for (cognitive, result) in best.into_iter().enumerate() {
                let global = if cognitive == 0 { &file_cc } else { &file_cog };
                if result.min < result.max {
                    if let Some(local) = result.choices.filter(|choice| choice != global) {
                        overrides
                            .entry((key.clone(), cognitive == 1))
                            .or_default()
                            .push(local);
                    }
                }
            }
        }
    }
    let mut witnesses = BTreeSet::from([cc.clone(), cog.clone()]);
    for ((_, cognitive), pieces) in overrides {
        let mut choices = if cognitive { cog.clone() } else { cc.clone() };
        for piece in pieces {
            assign(&mut choices, &piece);
        }
        witnesses.insert(choices);
    }
    let mut total = base;
    for fixed in witnesses {
        if search
            .explore(
                Component {
                    fixed: &fixed,
                    ..component
                },
                true,
                |view| {
                    total = total.max(measure(view, false)?.totals);
                    Ok(true)
                },
            )?
            .is_none()
        {
            return Ok(None);
        }
    }
    Ok(Some(total))
}

type FunctionBests = BTreeMap<FunctionKey, [Best; 2]>;

fn measure_piece(
    search: &mut Search,
    piece: Component,
    positions: &[(usize, usize)],
    several_functions: bool,
    measure: &mut impl FnMut(&Projection, bool) -> Result<super::Scores, String>,
) -> Result<([Best; 2], FunctionBests), String> {
    let mut file = [Best::default(), Best::default()];
    let mut functions: BTreeMap<FunctionKey, [Best; 2]> = BTreeMap::new();
    search.explore(piece, true, |view| {
        let scores = measure(view, several_functions)?;
        let choices = Rc::new(
            positions
                .iter()
                .map(|&(i, offset)| {
                    let selected = view
                        .conditions
                        .binary_search_by_key(&offset, |e| e.0)
                        .ok()
                        .map(|j| view.conditions[j].1);
                    (i, selected)
                })
                .collect(),
        );
        file[0].record(scores.totals.decisions, &choices);
        file[1].record(scores.totals.cognitive, &choices);
        for (key, decisions, cognitive) in scores.functions {
            let best = functions.entry(key).or_default();
            best[0].record(decisions, &choices);
            best[1].record(cognitive, &choices);
        }
        Ok(false)
    })?;
    Ok((file, functions))
}

#[derive(Default)]
struct Best {
    min: u64,
    max: u64,
    choices: Option<Choices>,
}

impl Best {
    fn record(&mut self, score: u64, choices: &Choices) {
        self.min = if self.choices.is_none() {
            score
        } else {
            self.min.min(score)
        };
        if self.choices.is_none() || score >= self.max {
            self.max = score;
            self.choices = Some(choices.clone());
        }
    }
}

fn assign(witness: &mut [Option<bool>], choices: &Choices) {
    for &(index, selected) in choices.iter() {
        witness[index] = selected;
    }
}

fn siblings(layout: &Structure, search: &Search, component: Component) -> Option<Vec<usize>> {
    if !layout.complete {
        return None;
    }
    let mut tests = Vec::new();
    for group in active_groups(layout, search, component) {
        if !group.neutral {
            group.statements.as_ref()?;
        }
        tests.extend(group.tests.iter().copied());
    }
    (tests.len() > 1).then_some(tests)
}

pub(super) fn residual<'a>(
    layout: &'a Structure,
    search: &Search,
    component: Component,
) -> Option<Vec<&'a [usize]>> {
    if !layout.complete {
        return None;
    }
    let mut complete = 0;
    let mut residual = Vec::new();
    for group in active_groups(layout, search, component) {
        if group.statements.is_some() {
            complete += 1;
        } else if !group.neutral {
            residual.push(group.tests.as_slice());
        }
    }
    (complete > 1 && !residual.is_empty()).then_some(residual)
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
