use crate::types::FunctionMetrics;
use rustc_hash::FxHashMap;

#[derive(Default)]
pub(super) struct Bodies {
    names: FxHashMap<(String, Option<String>), Links>,
    shared: bool,
}

#[derive(Default)]
struct Links {
    bodies: FxHashMap<usize, usize>,
    parents: FxHashMap<usize, usize>,
}

impl Bodies {
    pub fn observe(&mut self, f: &FunctionMetrics) {
        let (Some(body), Some(name)) = (f.body_anchor, &f.name) else {
            return;
        };
        let links = self
            .names
            .entry((name.clone(), f.container_name.clone()))
            .or_default();
        let previous = *links.bodies.entry(body).or_insert(f.anchor);
        if previous != f.anchor {
            let a = links.root(previous);
            let b = links.root(f.anchor);
            if a != b {
                links.parents.insert(a.max(b), a.min(b));
                self.shared = true;
            }
        }
    }

    pub fn merge(mut self, functions: &mut Vec<FunctionMetrics>) {
        if !self.shared {
            return;
        }
        let mut groups = FxHashMap::<_, Vec<FunctionMetrics>>::default();
        for f in std::mem::take(functions) {
            let root = f
                .name
                .as_ref()
                .and_then(|name| {
                    self.names
                        .get_mut(&(name.clone(), f.container_name.clone()))
                })
                .map_or(f.anchor, |links| links.root(f.anchor));
            groups
                .entry((root, f.name.clone(), f.container_name.clone()))
                .or_default()
                .push(f);
        }
        for group in groups.into_values() {
            let mut iter = group.into_iter();
            let mut best = iter.next().unwrap();
            let mut anchors = Vec::new();
            for f in iter {
                if anchors.is_empty() {
                    anchors.push(best.anchor);
                }
                anchors.push(f.anchor);
                super::update(&mut best, f);
            }
            best.alternate_anchors = anchors.into_iter().filter(|&a| a != best.anchor).collect();
            functions.push(best);
        }
        functions.sort_by_key(|f| (f.start_line, f.start_column));
    }
}

impl Links {
    fn root(&mut self, mut i: usize) -> usize {
        let start = i;
        while let Some(&next) = self.parents.get(&i) {
            i = next;
        }
        if start != i {
            self.parents.insert(start, i);
        }
        i
    }
}
