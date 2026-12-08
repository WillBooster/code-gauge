use crate::util::{included_ranges, Source};
use rustc_hash::FxHashMap;
use std::ops::Range;
use tree_sitter::{Node, Parser};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Arm {
    group: usize,
    index: usize,
}

struct Group {
    parent: Option<Arm>,
    headers: Vec<Range<usize>>,
}

pub(crate) struct PhysicalArms {
    utf16: Vec<u16>,
    groups: Vec<Group>,
    sections: Vec<(Range<usize>, Arm)>,
}

impl PhysicalArms {
    pub fn new(source: &Source<'_>) -> Self {
        let mut groups = Vec::<Group>::new();
        let mut sections = Vec::new();
        let mut active: Option<Arm> = None;
        let mut start = 0;
        for (header, word, _) in source.directives(true) {
            if !matches!(word.as_str(), "if" | "elif" | "else" | "endif") {
                continue;
            }
            if let Some(arm) = active.filter(|_| start < header.start) {
                sections.push((start..header.start, arm));
            }
            start = header.end;
            match word.as_str() {
                "if" => {
                    let arm = Arm {
                        group: groups.len(),
                        index: 0,
                    };
                    groups.push(Group {
                        parent: active,
                        headers: vec![header],
                    });
                    active = Some(arm);
                }
                "endif" => {
                    if let Some(arm) = active {
                        let group = &mut groups[arm.group];
                        group.headers.push(header);
                        active = group.parent;
                    }
                }
                _ => {
                    if let Some(arm) = active.as_mut() {
                        groups[arm.group].headers.push(header);
                        arm.index += 1;
                    }
                }
            }
        }
        Self {
            utf16: source.code.encode_utf16().collect(),
            groups,
            sections,
        }
    }

    pub fn measure_declarations(
        &self,
        functions: &mut [crate::types::FunctionMetrics],
        source: &Source<'_>,
        mut measure: impl FnMut(&str) -> Result<Vec<crate::types::FunctionMetrics>, String>,
    ) -> Result<(), String> {
        let mut declarations = FxHashMap::default();
        for function in functions {
            if let Some(arm) = self.arm_at(source.utf8_offset(function.anchor)) {
                let end = self.arm_at(source.utf8_offset(function.end_offset).saturating_sub(1));
                declarations
                    .entry((arm, end))
                    .or_insert_with(FxHashMap::default)
                    .insert(
                        (function.anchor, function.end_offset, function.name.clone()),
                        function,
                    );
            }
        }
        for ((start, end), mut targets) in declarations {
            let Some(view) = self.declaration_view(source.code, start, end) else {
                continue;
            };
            for function in measure(&view)? {
                if let Some(target) =
                    targets.remove(&(function.anchor, function.end_offset, function.name))
                {
                    target.ncss = function.ncss;
                    target.halstead_counts = function.halstead_counts;
                }
            }
        }
        Ok(())
    }

    fn arm_at(&self, offset: usize) -> Option<Arm> {
        let index = self
            .sections
            .partition_point(|(span, _)| span.end <= offset);
        self.sections
            .get(index)
            .and_then(|(span, arm)| span.contains(&offset).then_some(*arm))
    }

    fn declaration_view(&self, code: &str, start: Arm, end: Option<Arm>) -> Option<String> {
        let mut gaps = self.excluded(start)?;
        if let Some(end) = end.filter(|end| *end != start) {
            gaps.extend(self.excluded(end)?);
        }
        gaps.sort_unstable_by_key(|range| range.start);
        let mut result = String::with_capacity(code.len());
        let mut end = 0;
        for gap in gaps {
            if end < gap.start {
                result.push_str(&code[end..gap.start]);
            }
            if gap.end > end {
                crate::preprocessor::append(&mut result, &code[end.max(gap.start)..gap.end], false);
                end = gap.end;
            }
        }
        result.push_str(&code[end..]);
        Some(result)
    }

    pub fn visit(
        &self,
        source: &Source<'_>,
        inactive: Node<'_>,
        mut visit: impl FnMut(Node<'_>, Range<usize>),
    ) {
        let clip =
            source.utf8_offset(inactive.start_byte())..source.utf8_offset(inactive.end_byte());
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_c_sharp::LANGUAGE.into())
            .expect("linked C# grammar");
        let mut first = self
            .sections
            .partition_point(|(span, _)| span.end <= clip.start);
        while let Some((section, arm)) = self
            .sections
            .get(first)
            .filter(|(span, _)| span.start < clip.end)
        {
            let Some((arm, span)) = self.enclosing_arm(*arm, &clip) else {
                first += 1;
                continue;
            };
            let end = span.end.min(clip.end);
            first = self
                .sections
                .partition_point(|(s, _)| s.start < end.max(section.end));
            let Some(gaps) = self.excluded(arm) else {
                continue;
            };
            let ranges = included_ranges(source.code, gaps.clone());
            let Ok(tree) = crate::measure::parse_ranges(&mut parser, &self.utf16, &ranges) else {
                continue;
            };
            let nested = source
                .csharp_groups(tree.root_node())
                .into_iter()
                .filter(|group| {
                    group.first().unwrap().start >= span.start
                        && group.last().unwrap().end <= span.end
                })
                .collect();
            if let Ok(tree) =
                crate::csharp::join_groups(&mut parser, &self.utf16, source, tree, nested, gaps)
            {
                visit(tree.root_node(), span.start.max(clip.start)..end);
            }
        }
    }

    pub fn visit_syntax(
        &self,
        source: &Source<'_>,
        inactive: Node<'_>,
        visit: &mut impl FnMut(Node<'_>, &Range<usize>) -> bool,
    ) {
        self.visit(source, inactive, |root, clip| {
            self.visit_clip(source, root, clip, visit)
        });
    }

    fn visit_clip(
        &self,
        source: &Source<'_>,
        root: Node<'_>,
        clip: Range<usize>,
        visit: &mut impl FnMut(Node<'_>, &Range<usize>) -> bool,
    ) {
        let mut pending = vec![root];
        while let Some(node) = pending.pop() {
            let start = source.utf8_offset(node.start_byte());
            let end = source.utf8_offset(node.end_byte());
            if start >= clip.end || end <= clip.start {
                continue;
            }
            if node.kind() == "preproc_inactive" {
                if start > clip.start && end < clip.end {
                    self.visit_syntax(source, node, visit);
                }
                continue;
            }
            if start < clip.start || visit(node, &clip) {
                let first = pending.len();
                pending.extend(node.children(&mut node.walk()));
                pending[first..].reverse();
            }
        }
    }

    fn enclosing_arm(&self, mut arm: Arm, clip: &Range<usize>) -> Option<(Arm, Range<usize>)> {
        let mut span = self.body(arm)?;
        while let Some(parent) = self.groups[arm.group].parent {
            let outer = self.body(parent)?;
            if outer.start < clip.start || outer.end > clip.end {
                break;
            }
            arm = parent;
            span = outer;
        }
        Some((arm, span))
    }

    fn body(&self, arm: Arm) -> Option<Range<usize>> {
        let headers = &self.groups[arm.group].headers;
        Some(headers.get(arm.index)?.end..headers.get(arm.index + 1)?.start)
    }

    fn excluded(&self, mut arm: Arm) -> Option<Vec<Range<usize>>> {
        let mut gaps = Vec::new();
        loop {
            let group = &self.groups[arm.group];
            gaps.push(group.headers.first()?.start..group.headers.get(arm.index)?.end);
            gaps.push(group.headers.get(arm.index + 1)?.start..group.headers.last()?.end);
            let Some(parent) = group.parent else {
                return Some(gaps);
            };
            arm = parent;
        }
    }
}
