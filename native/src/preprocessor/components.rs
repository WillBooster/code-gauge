use super::{Directive, Header};
use crate::types::FunctionMetrics;
use std::collections::BTreeMap;
use std::ops::Range;

pub(super) fn components(
    code: &str,
    headers: &[Header],
    outer: &[Range<usize>],
    fixed: &[Option<bool>],
    cpp: bool,
) -> Vec<usize> {
    let mut groups = Groups::new(outer.len() + headers.len() + 1);
    let mut owners = Vec::with_capacity(headers.len());
    let mut enclosing: Vec<(usize, usize)> = Vec::new();
    let mut declaration_groups = Vec::new();
    for (i, header) in headers.iter().enumerate() {
        let body = outer
            .partition_point(|b| b.start < header.range.start)
            .checked_sub(1)
            .filter(|i| header.range.end <= outer[*i].end);
        let starts = matches!(header.directive, Directive::If(_));
        let parent = enclosing.last().copied();
        let surrounding = parent.filter(|_| !starts).map(|(_, owner)| owner);
        let owner = body.or(surrounding).unwrap_or(outer.len() + 1 + i);
        if let Some((_, parent)) = parent.filter(|(opener, _)| fixed[*opener].is_none() || !starts)
        {
            groups.join(owner, parent);
        }
        owners.push(owner);
        groups.link_inputs(owner, &header.directive, cpp);
        match header.directive {
            Directive::If(_) => {
                declaration_groups.push(body.is_none().then_some(header.range.end));
                enclosing.push((i, owner));
            }
            Directive::End => {
                enclosing.pop();
                if let Some(start) = declaration_groups.pop().flatten() {
                    groups.link_fragment(
                        code,
                        start..header.range.start,
                        header.range.end,
                        owner,
                        outer,
                    );
                }
            }
            _ => {}
        }
    }
    groups.number_conditions(headers, owners)
}

pub(super) fn outer_bodies(
    functions: &[FunctionMetrics],
    recovered: &[Range<usize>],
) -> Vec<Range<usize>> {
    let mut bodies: Vec<_> = functions
        .iter()
        .filter_map(|f| f.body_span.clone())
        .chain(recovered.iter().cloned())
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
    let mut last: &str = "";
    let mut standalone_macro = false;
    let mut previous_end = 0;
    for (start, word) in crate::cpp::Tokens::new(text).filter(|(_, w)| !trivia(w)) {
        match word {
            "{" => depth += 1,
            "}" => depth -= 1,
            _ => {}
        }
        if depth < 0 {
            return false;
        }
        let boundary = matches!(last, ";" | "}") || standalone_macro;
        standalone_macro = boundary
            && word.bytes().any(|b| b.is_ascii_uppercase())
            && word
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
            && (last.is_empty() || text[previous_end..start].contains('\n'));
        previous_end = start + word.len();
        last = word;
    }
    depth == 0 && (matches!(last, "" | ";" | "}") || standalone_macro)
}

struct Groups<'a> {
    parents: Vec<usize>,
    symbols: BTreeMap<&'a str, usize>,
    pasted: std::collections::BTreeSet<&'a str>,
    expansions: BTreeMap<&'a str, Vec<&'a str>>,
    reads: std::collections::BTreeSet<&'a str>,
}

impl<'a> Groups<'a> {
    fn new(count: usize) -> Self {
        Self {
            parents: (0..count).collect(),
            symbols: BTreeMap::new(),
            pasted: Default::default(),
            expansions: Default::default(),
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
            Directive::If(tokens) | Directive::Elif(tokens) => {
                let names = self.link_tokens(owner, tokens, cpp);
                self.reads.extend(names);
            }
            Directive::Define(def) => {
                self.link(owner, &def.name);
                let names = self.link_tokens(owner, &def.replacement, cpp);
                self.expansions.entry(&def.name).or_default().extend(names);
                if def.replacement.iter().any(|t| t == "##") {
                    self.pasted.insert(&def.name);
                }
            }
            Directive::Undef(name) => self.link(owner, name),
            _ => {}
        }
    }
    fn link_tokens(&mut self, owner: usize, tokens: &'a [String], cpp: bool) -> Vec<&'a str> {
        let mut names = Vec::new();
        for (i, token) in tokens.iter().enumerate() {
            if token.starts_with(|c: char| c == '_' || c.is_alphabetic())
                && !matches!(token.as_str(), "defined" | "true" | "false")
                && !(cpp && super::condition::cpp_operator(token) != token)
            {
                let before = &tokens[..i];
                if !before.last().is_some_and(|t| t == "defined")
                    && !(before.last().is_some_and(|t| t == "(")
                        && before.iter().rev().nth(1).is_some_and(|t| t == "defined"))
                {
                    names.push(token.as_str());
                }
                self.link(owner, token);
            } else if token.contains('\'') {
                self.link(owner, "character encoding");
            }
        }
        names
    }

    fn expands_paste(&self) -> bool {
        let mut pending: Vec<_> = self.reads.iter().copied().collect();
        let mut visited = std::collections::BTreeSet::new();
        while let Some(name) = pending.pop() {
            if self.pasted.contains(name) {
                return true;
            }
            if visited.insert(name) {
                pending.extend(self.expansions.get(name).into_iter().flatten().copied());
            }
        }
        false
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
        if self.expands_paste() {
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
pub(super) fn gates(code: &str, headers: &[Header], bodies: &[Range<usize>]) -> Vec<Vec<usize>> {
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

fn trivia(word: &str) -> bool {
    word.trim().is_empty() || word.starts_with("//") || word.starts_with("/*")
}

// A plain typedef contributes no structural metric. Partial declarations and executable syntax
// remain relevant because projecting them can change a neighboring function.
pub(super) fn relevant_headers(code: &str, headers: &[Header], language: &str) -> Vec<bool> {
    let mut relevant = vec![false; headers.len()];
    let mut enclosing = Vec::new();
    for (i, header) in headers.iter().enumerate() {
        match header.directive {
            Directive::If(_) => enclosing.push(i),
            Directive::End => {
                enclosing.pop();
            }
            _ => {}
        }
        if let Some(&opener) = enclosing.last() {
            let end = headers
                .get(i + 1)
                .map_or(code.len(), |next| next.range.start);
            if !metric_free(&code[header.range.end..end], language) {
                relevant[opener] = true;
            }
        }
    }
    relevant
}

fn metric_free(code: &str, language: &str) -> bool {
    let mut in_typedef = false;
    for (_, word) in crate::cpp::Tokens::new(code).filter(|(_, w)| !trivia(w)) {
        if !in_typedef {
            if language == "csharp" || word != "typedef" {
                return false;
            }
            in_typedef = true;
        } else if word == ";" {
            in_typedef = false;
        } else if word != "*" && !word.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return false;
        }
    }
    !in_typedef
}
