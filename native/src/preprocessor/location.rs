use super::{macros, Header};

pub(super) struct Mapping {
    next_line: usize,
    base: Base,
}

enum Base {
    Known(u64),
    External(String, usize),
}

impl Default for Mapping {
    fn default() -> Self {
        Self {
            next_line: 1,
            base: Base::Known(1),
        }
    }
}

pub(super) struct Site<'a> {
    pub mapping: &'a Mapping,
    pub header: &'a Header,
}

impl Mapping {
    pub fn number(&self, physical: usize) -> String {
        let delta = physical.saturating_sub(self.next_line);
        match &self.base {
            Base::Known(n) => (n + delta as u64).to_string(),
            Base::External(name, offset) => format!("({name} + {})", offset + delta),
        }
    }

    pub fn apply(
        &mut self,
        header: &Header,
        state: &super::Active<'_>,
        cpp: bool,
    ) -> Result<Option<String>, String> {
        match &header.directive {
            super::Directive::Line(tokens) if state.active => {
                self.reset(header, tokens, &state.definitions, cpp)
            }
            _ => Ok(None),
        }
    }

    fn reset(
        &mut self,
        header: &Header,
        tokens: &[String],
        defs: &macros::Definitions<'_>,
        cpp: bool,
    ) -> Result<Option<String>, String> {
        let words = macros::expand(
            tokens,
            defs,
            !cpp,
            Some(&Site {
                mapping: self,
                header,
            }),
        )?;
        let Some(first) = words.first() else {
            return Err("missing line number in line directive".into());
        };
        self.next_line = header.next_line;
        if let Ok(n) = first.parse::<u32>() {
            self.base = Base::Known(u64::from(n));
            return Ok((n > i32::MAX as u32).then(|| "0".to_owned()));
        }
        if first.starts_with(|c: char| c == '_' || c.is_alphabetic())
            && first.chars().all(|c| c == '_' || c.is_alphanumeric())
        {
            self.base = Base::External(first.clone(), 0);
            return Ok(Some(format!(
                "defined({first}) && ({first} >= 1) && ({first} <= 2147483647)"
            )));
        }
        if let Some((name, offset)) = first
            .strip_prefix('(')
            .and_then(|s| s.strip_suffix(')'))
            .and_then(|s| s.split_once(" + "))
        {
            if let Ok(offset) = offset.parse::<usize>() {
                self.base = Base::External(name.to_owned(), offset);
                return Ok(Some(format!("({first} >= 1) && ({first} <= 2147483647)")));
            }
        }
        Err(format!(
            "unsupported line number in line directive: {first}"
        ))
    }
}
