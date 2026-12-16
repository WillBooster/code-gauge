use super::{Directive, Header};

pub(super) struct Group {
    /// The `#if` and `#elif` headers.
    pub tests: Vec<usize>,
    pub parent: Option<usize>,
}

/// The conditional groups, in the order of their `#if`.
pub(super) fn groups(headers: &[Header]) -> Vec<Group> {
    let mut groups = Vec::<Group>::new();
    let mut open = Vec::new();
    for (i, h) in headers.iter().enumerate() {
        match h.directive {
            Directive::If(_) => {
                open.push(groups.len());
                groups.push(Group {
                    tests: vec![i],
                    parent: open.iter().rev().nth(1).copied(),
                });
            }
            Directive::Elif(_) => groups[*open.last().unwrap()].tests.push(i),
            Directive::End => {
                open.pop();
            }
            _ => {}
        }
    }
    groups
}
