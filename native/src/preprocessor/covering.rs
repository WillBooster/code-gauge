use super::components::components;
use super::structure::{self, Group};
use super::{
    dependencies, Component, Conditional, Directive, Directives, Search, Selection,
    NO_FEASIBLE_ERROR,
};
use smtlite::Model;
use std::collections::BTreeMap;

/// Feasible configurations in which every arm that any feasible configuration activates is active
/// at least once, among the arms searched, with the space they were chosen in. Each independent
/// group of conditions contributes at most one configuration per arm, and the groups share
/// configurations.
pub(crate) struct Coverage<'a> {
    pub selections: Vec<Selection>,
    pub space: Space<'a>,
}

impl<'a> Directives<'a> {
    /// The coverage of the arms whose opening header `searched` marks; another arm is active in
    /// a configuration only when the search for a marked arm makes it so.
    pub fn coverage_of(&'a self, searched: &[bool]) -> Result<Coverage<'a>, String> {
        let count = self.headers.len();
        let mut space = Space::new(self)?;
        let base = space
            .search
            .project_with(&vec![&space.baseline; count], &space.owners)?
            .ok_or(NO_FEASIBLE_ERROR)?;
        let mut covered = base.regions.clone();
        let mut chosen: BTreeMap<usize, Vec<Model>> = BTreeMap::new();
        for (arm, header) in self.headers.iter().enumerate() {
            let opens = matches!(
                header.directive,
                Directive::If(_) | Directive::Elif(_) | Directive::Else
            );
            if covered[arm] || !opens || !searched[arm] || self.reaches_error(arm) {
                continue;
            }
            let mut fixed = vec![None; count];
            fixed[arm] = Some(true);
            let Some((model, selection)) = space.configuration(arm, &fixed)? else {
                continue;
            };
            for (flag, &active) in covered.iter_mut().zip(&selection.regions) {
                *flag |= active;
            }
            chosen.entry(space.owners[arm]).or_default().push(model);
        }
        let rounds = chosen.values().map(Vec::len).max().unwrap_or(0);
        let mut selections = vec![base];
        for round in 0..rounds {
            let combined: Vec<&Model> = space
                .owners
                .iter()
                .map(|owner| {
                    chosen
                        .get(owner)
                        .and_then(|models| models.get(round))
                        .unwrap_or(&space.baseline)
                })
                .collect();
            let selection = space
                .search
                .project_with(&combined, &space.owners)?
                .ok_or("independent preprocessor conditions could not be combined")?;
            if !selections.contains(&selection) {
                selections.push(selection);
            }
        }
        Ok(Coverage { selections, space })
    }

    /// Whether the arm opened by header `arm` holds an `#error` outside its nested groups, so
    /// that every configuration activating the arm is infeasible.
    fn reaches_error(&self, arm: usize) -> bool {
        let mut depth = 0usize;
        for header in &self.headers[arm + 1..] {
            match header.directive {
                Directive::If(_) => depth += 1,
                Directive::End if depth == 0 => return false,
                Directive::End => depth -= 1,
                Directive::Elif(_) | Directive::Else if depth == 0 => return false,
                Directive::Error if depth == 0 => return true,
                _ => {}
            }
        }
        false
    }
}

/// The configurations of a file's directives, divided into independent components, with a
/// baseline configuration for each component that a search leaves undecided.
pub(crate) struct Space<'a> {
    search: Search<'a>,
    owners: Vec<usize>,
    groups: Vec<Group>,
    baseline: Model,
}

impl<'a> Space<'a> {
    fn new(directives: &'a Directives) -> Result<Self, String> {
        let mut search = directives.search(vec![true; directives.headers.len()]);
        let baseline = search.baseline()?;
        Ok(Self {
            search,
            owners: components(&directives.headers, directives.language),
            groups: structure::groups(&directives.headers),
            baseline,
        })
    }

    /// Whether some feasible configuration reaches each group without activating any of its
    /// arms, which covers the empty arm of a group without `#else`.
    pub fn fall_through(&mut self, groups: &[Conditional]) -> Result<Vec<bool>, String> {
        groups
            .iter()
            .map(|group| {
                let mut fixed = vec![None; self.owners.len()];
                for arm in &group.arms {
                    fixed[arm.header] = Some(false);
                }
                fixed[group.end] = Some(true);
                Ok(self.configuration(group.end, &fixed)?.is_some())
            })
            .collect()
    }

    /// A feasible configuration that activates the arm that header `arm` opens, if any.
    pub fn activate(&mut self, arm: usize) -> Result<Option<Selection>, String> {
        let mut fixed = vec![None; self.owners.len()];
        fixed[arm] = Some(true);
        Ok(self
            .configuration(arm, &fixed)?
            .map(|(_, selection)| selection))
    }

    /// A feasible configuration that makes the decisions `fixed` about the regions of the
    /// component of header `header`, with the other components at their baseline.
    fn configuration(
        &mut self,
        header: usize,
        fixed: &[Option<bool>],
    ) -> Result<Option<(Model, Selection)>, String> {
        let models = vec![&self.baseline; fixed.len()];
        let pinned = Pinned {
            fixed,
            index: self.owners[header],
            owners: &self.owners,
            baseline: &models,
        };
        pinned.configuration(&mut self.search, &self.groups)
    }
}

fn matches(selection: &Selection, fixed: &[Option<bool>]) -> bool {
    fixed
        .iter()
        .zip(&selection.regions)
        .all(|(fixed, &active)| fixed.is_none_or(|fixed| fixed == active))
}

/// Decisions about the regions of one component to make, with the other components at their
/// baseline.
struct Pinned<'a> {
    fixed: &'a [Option<bool>],
    /// The component.
    index: usize,
    owners: &'a [usize],
    baseline: &'a [&'a Model],
}

impl Pinned<'_> {
    /// A feasible configuration of the component that makes the decisions, or `None` if none
    /// does. The search first decides only the conditions that the decisions depend on, so that
    /// decisions that no configuration makes are not proven so by enumerating unrelated
    /// conditions.
    fn configuration(
        &self,
        search: &mut Search,
        groups: &[Group],
    ) -> Result<Option<(Model, Selection)>, String> {
        let component = Component {
            owners: self.owners,
            index: self.index,
            baseline: self.baseline,
            fixed: self.fixed,
        };
        let all = std::mem::replace(
            &mut search.live,
            dependencies::required(search.headers, groups, |i| self.fixed[i].is_some()),
        );
        let seed = search.explore(component);
        search.live = all;
        let Some(model) = seed? else {
            return Ok(None);
        };
        if let Some(selection) = self.project(search, &model)? {
            return Ok(Some((model, selection)));
        }
        let Some(model) = search.explore(component)? else {
            return Ok(None);
        };
        Ok(self
            .project(search, &model)?
            .map(|selection| (model, selection)))
    }

    /// Projects every condition with `model` for the component, if that makes the decisions.
    fn project(&self, search: &mut Search, model: &Model) -> Result<Option<Selection>, String> {
        let models: Vec<&Model> = self
            .owners
            .iter()
            .zip(self.baseline)
            .map(|(&owner, &baseline)| if owner == self.index { model } else { baseline })
            .collect();
        let selection = search.project_with(&models, self.owners)?;
        Ok(selection.filter(|selection| matches(selection, self.fixed)))
    }
}
