use super::{Directive, Header};
use crate::types::FunctionMetrics;
use std::collections::BTreeMap;
use std::ops::Range;

pub(super) fn components(
    code: &str,
    headers: &[Header],
    functions: &[FunctionMetrics],
    fixed: &[Option<bool>],
    cpp: bool,
) -> Vec<usize> {
    let outer = outer_bodies(functions);
    let mut groups = Groups::new(outer.len() + headers.len() + 1);
    let mut owners = Vec::with_capacity(headers.len());
    let mut enclosing: Vec<(usize, usize)> = Vec::new();
    let mut top_start = None;
    for (i, header) in headers.iter().enumerate() {
        let body = outer
            .partition_point(|b| b.start < header.range.start)
            .checked_sub(1)
            .filter(|i| header.range.end <= outer[*i].end);
        let starts = matches!(header.directive, Directive::If(_));
        let parent = enclosing.last().copied();
        let surrounding = parent.filter(|_| !starts).map(|(_, owner)| owner);
        let owner = body.or(surrounding).unwrap_or(outer.len() + 1 + i);
        if enclosing.is_empty() && body.is_none() && starts {
            top_start = Some(header.range.end);
        }
        if let Some((_, parent)) = parent.filter(|(opener, _)| fixed[*opener].is_none() || !starts)
        {
            groups.join(owner, parent);
        }
        owners.push(owner);
        groups.link_inputs(owner, &header.directive, cpp);
        match header.directive {
            Directive::If(_) => enclosing.push((i, owner)),
            Directive::End => {
                enclosing.pop();
                if let Some(start) = top_start.filter(|_| enclosing.is_empty()) {
                    top_start = None;
                    groups.link_fragment(
                        code,
                        start..header.range.start,
                        header.range.end,
                        owner,
                        &outer,
                    );
                }
            }
            _ => {}
        }
    }
    groups.number_conditions(headers, owners)
}

fn outer_bodies(functions: &[FunctionMetrics]) -> Vec<Range<usize>> {
    let mut bodies: Vec<_> = functions
        .iter()
        .filter_map(|f| f.body_span.clone())
        .collect();
    bodies.sort_unstable_by_key(|r| (r.start, std::cmp::Reverse(r.end)));
    let mut outer = Vec::new();
    for body in bodies {
        if outer
            .last()
            .is_none_or(|last: &Range<usize>| body.start >= last.end)
        {
            outer.push(body);
        }
    }
    outer
}

fn complete_declarations(text: &str) -> bool {
    let mut depth = 0i32;
    let mut last = "";
    for line in text
        .lines()
        .filter(|line| !line.trim_start().starts_with(['#', '%']))
    {
        for (_, word) in crate::cpp::Tokens::new(line)
            .filter(|(_, w)| !w.trim().is_empty() && !w.starts_with("//") && !w.starts_with("/*"))
        {
            match word {
                "{" => depth += 1,
                "}" => depth -= 1,
                _ => {}
            }
            if depth < 0 {
                return false;
            }
            last = word;
        }
    }
    depth == 0 && matches!(last, "" | ";" | "}")
}

struct Groups<'a> {
    parents: Vec<usize>,
    symbols: BTreeMap<&'a str, usize>,
    pasted: Vec<(usize, &'a str)>,
    reads: std::collections::BTreeSet<&'a str>,
}

impl<'a> Groups<'a> {
    fn new(count: usize) -> Self {
        Self {
            parents: (0..count).collect(),
            symbols: BTreeMap::new(),
            pasted: Vec::new(),
            reads: Default::default(),
        }
    }

    fn link_fragment(
        &mut self,
        code: &str,
        span: Range<usize>,
        end: usize,
        owner: usize,
        bodies: &[Range<usize>],
    ) {
        if complete_declarations(&code[span.clone()]) {
            return;
        }

        let first = bodies.partition_point(|body| body.end <= span.start);
        let next = bodies.partition_point(|body| body.start < end);
        for intersecting in first..next {
            self.join(owner, intersecting);
        }
        if next < bodies.len() {
            self.join(owner, next);
        }
    }
    fn link_inputs(&mut self, owner: usize, directive: &'a Directive, cpp: bool) {
        match directive {
            Directive::If(tokens) | Directive::Elif(tokens) => self.link_tokens(owner, tokens, cpp),
            Directive::Define(def) => {
                self.link(owner, &def.name);
                self.link_tokens(owner, &def.replacement, cpp);
                if def.replacement.iter().any(|t| t == "##") {
                    self.pasted.push((owner, &def.name));
                }
            }
            Directive::Undef(name) => self.link(owner, name),
            _ => {}
        }
    }
    fn link_tokens(&mut self, owner: usize, tokens: &'a [String], cpp: bool) {
        for token in tokens {
            if token.starts_with(|c: char| c == '_' || c.is_alphabetic())
                && !matches!(token.as_str(), "defined" | "true" | "false")
                && !(cpp && super::condition::cpp_operator(token) != token)
            {
                self.reads.insert(token);
                self.link(owner, token);
            } else if token.contains('\'') {
                self.link(owner, "character encoding");
            }
        }
    }
    fn link(&mut self, owner: usize, name: &'a str) {
        if let Some(other) = self.symbols.insert(name, owner) {
            self.join(owner, other);
        }
    }
    fn join(&mut self, a: usize, b: usize) {
        let a = self.root(a);
        let b = self.root(b);
        self.parents[a] = b;
    }
    fn root(&mut self, mut i: usize) -> usize {
        while self.parents[i] != i {
            self.parents[i] = self.parents[self.parents[i]];
            i = self.parents[i];
        }
        i
    }
    fn number_conditions(mut self, headers: &[Header], owners: Vec<usize>) -> Vec<usize> {
        if self
            .pasted
            .iter()
            .any(|(_, name)| self.reads.contains(name))
        {
            // A pasted name can refer to any input, including an otherwise unrelated external macro.
            return vec![0; owners.len()];
        }
        let mut indices = BTreeMap::new();
        for (h, owner) in headers.iter().zip(&owners) {
            if matches!(h.directive, Directive::If(_) | Directive::Elif(_)) {
                let next = indices.len();
                indices.entry(self.root(*owner)).or_insert(next);
            }
        }
        owners
            .into_iter()
            .map(|i| indices.get(&self.root(i)).copied().unwrap_or(0))
            .collect()
    }
}

// A whole-declaration conditional can be held at one arm while its children vary independently.
// code-gauge-allow functionCognitiveComplexity -- matching arm boundaries share a nesting stack and an eligibility check
pub(super) fn gates(
    code: &str,
    headers: &[Header],
    functions: &[FunctionMetrics],
) -> Vec<Vec<usize>> {
    let bodies = outer_bodies(functions);
    let mut stack: Vec<(Vec<usize>, usize, bool)> = Vec::new();
    let mut result = Vec::new();
    for (i, h) in headers.iter().enumerate() {
        match h.directive {
            Directive::If(_) => {
                let preceding = bodies.partition_point(|b| b.start < h.range.start);
                let outside = preceding == 0 || bodies[preceding - 1].end <= h.range.start;
                stack.push((vec![i], h.range.end, outside));
            }
            Directive::Elif(_) | Directive::Else | Directive::End => {
                let (tests, start, eligible) = stack.last_mut().unwrap();
                *eligible = *eligible && complete_declarations(&code[*start..h.range.start]);
                *start = h.range.end;
                if matches!(h.directive, Directive::Elif(_)) {
                    tests.push(i);
                }
                if matches!(h.directive, Directive::End) {
                    let (tests, _, eligible) = stack.pop().unwrap();
                    if eligible
                        && headers[tests[0] + 1..i]
                            .iter()
                            .any(|inner| matches!(inner.directive, Directive::If(_)))
                    {
                        result.push(tests);
                    }
                }
            }
            _ => {}
        }
    }
    result.sort_unstable_by_key(|g| g[0]);
    result
}
