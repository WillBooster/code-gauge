use super::{Directive, Header};
use std::collections::BTreeMap;
use std::ops::Range;

pub(super) fn components(
    headers: &[Header],
    outer: &[Range<usize>],
    fixed: &[Option<bool>],
    language: &str,
    live: &[bool],
    held: &BTreeMap<String, bool>,
) -> Vec<usize> {
    let mut groups = Groups::new(outer.len() + headers.len() + 1, headers, held);
    let mut owners = Vec::with_capacity(headers.len());
    let mut enclosing: Vec<(usize, usize)> = Vec::new();
    for (i, header) in headers.iter().enumerate() {
        if !live[i] {
            owners.push(outer.len());
            continue;
        }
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
        groups.link_inputs(owner, &header.directive, language);
        match header.directive {
            Directive::If(_) => {
                enclosing.push((i, owner));
            }
            Directive::End => {
                let (opener, group) = enclosing.pop().unwrap();
                let span = headers[opener].range.start..header.range.end;
                groups.join_crossing(group, outer, span);
            }
            _ => {}
        }
    }
    groups.number_conditions(headers, owners)
}

struct Groups<'a> {
    parents: Vec<usize>,
    held: std::collections::BTreeSet<String>,
    symbols: BTreeMap<&'a str, usize>,
    probes: BTreeMap<&'a str, BTreeMap<&'a [String], usize>>,
    pasted: std::collections::BTreeSet<&'a str>,
    expansions: BTreeMap<&'a str, Vec<&'a str>>,
    reads: std::collections::BTreeSet<&'a str>,
    local_names: std::collections::BTreeSet<&'a str>,
}

impl<'a> Groups<'a> {
    fn new(count: usize, headers: &'a [Header], held: &BTreeMap<String, bool>) -> Self {
        Self {
            parents: (0..count).collect(),
            held: held.keys().cloned().collect(),
            symbols: BTreeMap::new(),
            probes: BTreeMap::new(),
            pasted: Default::default(),
            expansions: Default::default(),
            reads: Default::default(),
            local_names: headers
                .iter()
                .filter_map(|header| match &header.directive {
                    Directive::Define(def) => Some(def.name.as_str()),
                    Directive::Undef(name) => Some(name.as_str()),
                    Directive::Line(_) => Some("__LINE__"),
                    _ => None,
                })
                .collect(),
        }
    }

    fn join_crossing(&mut self, group: usize, outer: &[Range<usize>], span: Range<usize>) {
        let first = outer.partition_point(|scope| scope.end <= span.start);
        for (offset, scope) in outer[first..]
            .iter()
            .enumerate()
            .take_while(|(_, scope)| scope.start < span.end)
        {
            if scope.start < span.start || scope.end > span.end {
                self.join(group, first + offset);
            }
        }
    }

    fn link_inputs(&mut self, owner: usize, directive: &'a Directive, language: &str) {
        match directive {
            Directive::If(tokens) | Directive::Elif(tokens) => {
                let names = self.link_tokens(owner, tokens, language, true);
                self.reads.extend(names);
            }
            Directive::Define(def) => {
                self.link(owner, &def.name);
                let names = self.link_tokens(owner, &def.replacement, language, false);
                self.expansions.entry(&def.name).or_default().extend(names);
                if def
                    .replacement
                    .iter()
                    .any(|t| matches!(t.as_str(), "##" | "%:%:"))
                {
                    self.pasted.insert(&def.name);
                }
            }
            Directive::Line(tokens) => {
                self.link(owner, "__LINE__");
                let names = self.link_tokens(owner, tokens, language, false);
                self.reads.extend(names);
            }
            Directive::Undef(name) => self.link(owner, name),
            _ => {}
        }
    }
    fn link_tokens(
        &mut self,
        owner: usize,
        tokens: &'a [String],
        language: &str,
        queries: bool,
    ) -> Vec<&'a str> {
        let mut names = Vec::new();
        let mut skip = 0;
        for (i, token) in tokens.iter().enumerate() {
            if i < skip {
                continue;
            }
            if let Some(size) = queries
                .then(|| self.link_query(owner, &tokens[i..]))
                .flatten()
            {
                skip = i + size;
                continue;
            }
            let defined_operand = super::dependencies::defined_operand(tokens, i);
            if self.is_input(token, language, defined_operand) {
                if !defined_operand {
                    names.push(token.as_str());
                }
                self.link(owner, token);
            } else if token.contains('\'') {
                self.link(owner, "character encoding");
            }
        }
        if language == "c" && names.contains(&"true") {
            self.link(owner, "__STDC_VERSION__");
        }
        names
    }

    fn link_query(&mut self, owner: usize, tokens: &'a [String]) -> Option<usize> {
        let (name, rest) = tokens.split_first()?;
        if self.local_names.contains(name.as_str()) || rest.first()?.as_str() != "(" {
            return None;
        }
        let arg = &rest[1..];
        let size = match name.as_str() {
            "__has_include" | "__has_include_next" if arg.first()?.starts_with('"') => 1,
            "__has_include" | "__has_include_next" if arg.first()? == "<" => {
                arg.iter().position(|t| t == ">")? + 1
            }
            "__has_builtin"
            | "__has_feature"
            | "__has_extension"
            | "__has_attribute"
            | "__has_c_attribute"
            | "__has_cpp_attribute" => {
                let size = if arg.get(1).is_some_and(|t| t == "::") {
                    3
                } else {
                    1
                };
                if arg
                    .get(..size)?
                    .iter()
                    .any(|t| self.local_names.contains(t.as_str()) || t == "__LINE__")
                {
                    return None;
                }
                size
            }
            _ => return None,
        };
        if arg.get(size)? != ")" {
            return None;
        }
        if let Some(previous) = self
            .probes
            .entry(name)
            .or_default()
            .insert(&arg[..size], owner)
        {
            self.join(previous, owner);
        }
        Some(size + 3)
    }

    fn is_input(&self, token: &str, language: &str, defined_operand: bool) -> bool {
        if self.held.contains(token) && (defined_operand || language == "csharp") {
            return false;
        }
        if token == "defined" || !token.starts_with(|c: char| c == '_' || c.is_alphabetic()) {
            return false;
        }
        if self.local_names.contains(token) {
            return true;
        }
        if token == "__LINE__" && language != "csharp" {
            return false;
        }
        let literal = language != "c" && matches!(token, "true" | "false")
            || language == "cpp" && super::tokens::cpp_operator(token) != token;
        defined_operand || !literal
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
        for (name, keys) in std::mem::take(&mut self.probes) {
            if let Some(&shared) = self.symbols.get(name) {
                for owner in keys.into_values() {
                    self.join(owner, shared);
                }
            }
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
