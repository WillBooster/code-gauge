use super::spelling::Part;
use super::{Directive, Header};
use std::collections::BTreeSet;

pub(super) type Lookup<'a> = dyn Fn(&[Part]) -> Result<String, String> + 'a;
type Test<'a> = dyn FnMut(String) -> Result<bool, String> + 'a;

#[derive(Default)]
pub(super) struct Names<'a> {
    known: Option<BTreeSet<&'a str>>,
    literals: BTreeSet<String>,
    generated: Vec<(Vec<Part>, String)>,
}

impl<'a> Names<'a> {
    pub fn resolve(
        &mut self,
        parts: &[Part],
        headers: &'a [Header],
        test: &mut Test<'_>,
    ) -> Result<String, String> {
        if let [Part::Text(name)] = parts {
            if self.literals.contains(name) {
                return Ok(name.clone());
            }
            for (other, representative) in &self.generated {
                if matches_name(other, name, test)? {
                    return Ok(representative.clone());
                }
            }
            self.literals.insert(name.clone());
            return Ok(name.clone());
        }
        let known = self.known.get_or_insert_with(|| known_names(headers));
        for candidate in known
            .iter()
            .copied()
            .chain(self.literals.iter().map(String::as_str))
        {
            if matches_name(parts, candidate, test)? {
                return Ok(candidate.into());
            }
        }
        for (other, representative) in &self.generated {
            if equal(parts, other, test)? {
                return Ok(representative.clone());
            }
        }
        let name = representative(self.generated.len(), known, parts);
        self.generated.push((parts.to_vec(), name.clone()));
        Ok(name)
    }
}

fn representative(index: usize, known: &BTreeSet<&str>, parts: &[Part]) -> String {
    let mut name = format!("__code_gauge_pasted_{}", index);
    let quoted = matches!(parts.first(),Some(Part::Text(s)) if s.starts_with('"'));
    loop {
        let spelling = if quoted {
            format!("\"{name}\"")
        } else {
            name.clone()
        };
        if !known.contains(spelling.as_str()) {
            return spelling;
        }
        name.push('_');
    }
}

fn known_names(headers: &[Header]) -> BTreeSet<&str> {
    let mut names = BTreeSet::new();
    for header in headers {
        let words = match &header.directive {
            Directive::If(tokens) | Directive::Elif(tokens) | Directive::Line(tokens) => tokens,
            Directive::Define(def) => {
                names.insert(def.name.as_str());
                &def.replacement
            }
            Directive::Undef(name) => {
                names.insert(name);
                continue;
            }
            _ => continue,
        };
        names.extend(
            words
                .iter()
                .map(String::as_str)
                .filter(|t| t.starts_with('"') || crate::cpp::identifier(t)),
        );
    }
    names
}

fn matches_name(parts: &[Part], mut candidate: &str, test: &mut Test<'_>) -> Result<bool, String> {
    let mut parts = parts;
    if let Some((Part::Text(prefix), tail)) = parts.split_first() {
        let Some(rest) = candidate.strip_prefix(prefix) else {
            return Ok(false);
        };
        candidate = rest;
        parts = tail;
    }
    if let Some((Part::Text(suffix), head)) = parts.split_last() {
        let Some(rest) = candidate.strip_suffix(suffix) else {
            return Ok(false);
        };
        candidate = rest;
        parts = head;
    }
    if let [Part::Decimal(line)] = parts {
        let Ok(n) = candidate.parse::<u64>() else {
            return Ok(false);
        };
        return if n.to_string() == candidate {
            test(format!("({line}) == {n}"))
        } else {
            Ok(false)
        };
    }
    equal(parts, &[Part::Text(candidate.into())], test)
}

fn equal(left: &[Part], right: &[Part], test: &mut Test<'_>) -> Result<bool, String> {
    if left == right {
        return Ok(true);
    }
    let literals = |parts: &[Part]| {
        parts
            .iter()
            .filter_map(|p| {
                if let Part::Text(t) = p {
                    Some(t.as_str())
                } else {
                    None
                }
            })
            .flat_map(str::bytes)
            .filter(|b| !b.is_ascii_digit())
            .collect::<Vec<_>>()
    };
    if literals(left) != literals(right) {
        return Ok(false);
    }
    if let ([Part::Text(a), Part::Decimal(x)], [Part::Text(b), Part::Decimal(y)]) = (left, right) {
        if a == b {
            return test(format!("({x}) == ({y})"));
        }
    }
    let a = bytes(left, test)?;
    let b = bytes(right, test)?;
    if a.len() != b.len() {
        return Ok(false);
    }
    let tests: Vec<_> = a
        .iter()
        .zip(b)
        .filter(|(x, y)| **x != *y)
        .map(|(x, y)| format!("({x} == {y})"))
        .collect();
    if tests.is_empty() {
        Ok(true)
    } else {
        test(tests.join(" && "))
    }
}

fn bytes(parts: &[Part], test: &mut Test<'_>) -> Result<Vec<String>, String> {
    let mut result = Vec::new();
    for part in parts {
        match part {
            Part::Text(s) => result.extend(s.bytes().map(|b| b.to_string())),
            Part::Decimal(line) => {
                let mut width = 1;
                while width < 10 && test(format!("({line}) >= {}", 10u64.pow(width)))? {
                    width += 1;
                }
                let digits = super::spelling::digits_expression(line, 16);
                for i in (0..width).rev() {
                    result.push(format!("(48 + (({digits} >> {}) & 15))", i * 4));
                }
            }
        }
    }
    Ok(result)
}
