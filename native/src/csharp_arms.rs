use crate::util::{included_ranges, Source};
use std::ops::Range;
use tree_sitter::{Node, Parser};

#[derive(Clone, Copy)]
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
        let first = self
            .sections
            .partition_point(|(span, _)| span.end <= clip.start);
        for (span, arm) in self.sections[first..]
            .iter()
            .take_while(|(span, _)| span.start < clip.end)
        {
            let Some(gaps) = self.excluded(*arm) else {
                continue;
            };
            let ranges = included_ranges(source.code, gaps);
            if let Ok(tree) = crate::measure::parse_ranges(&mut parser, &self.utf16, &ranges) {
                visit(
                    tree.root_node(),
                    span.start.max(clip.start)..span.end.min(clip.end),
                );
            }
        }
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
