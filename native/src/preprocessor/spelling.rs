#[derive(Clone, PartialEq)]
pub(super) enum Part {
    Text(String),
    Decimal(String),
}

pub(super) enum Word {
    Text(String),
    Pasted(Vec<Part>),
}

impl Word {
    pub fn expression(self, cpp: bool) -> Result<String, String> {
        match self {
            Self::Text(text) => {
                if text.starts_with(|c: char| c.is_ascii_digit()) {
                    if let Some((digits, unsigned)) = modern_suffix(&text, cpp) {
                        return Ok(format!("{digits}{}", if unsigned { "U" } else { "" }));
                    }
                }
                Ok(text)
            }
            Self::Pasted(parts) => render(parts, cpp),
        }
    }
}

fn render(mut parts: Vec<Part>, cpp: bool) -> Result<String, String> {
    let (unsigned, radix) = integer_format(&mut parts, cpp);
    let mut value = String::new();
    for part in parts {
        let (digits, factor) = match part {
            Part::Text(text) if text.is_empty() => continue,
            Part::Text(text) => {
                let text = text.replace('\'', "");
                let value = u64::from_str_radix(&text, radix)
                    .map_err(|_| "unsupported pasted spelling with a symbolic line number")?;
                (
                    value.to_string(),
                    u64::from(radix).wrapping_pow(text.len() as u32).to_string(),
                )
            }
            Part::Decimal(line) => (converted(&line, radix), width_factor(&line, radix)),
        };
        value = if value.is_empty() {
            digits
        } else {
            format!("(({value}) * ({factor}) + ({digits}))")
        };
        if value.len() > 65_536 {
            return Err("symbolic numeric token exceeded its expression limit".into());
        }
    }
    if unsigned {
        value = format!("(({value}) + 0ULL)");
    } else {
        value = format!(r#""pasted integer"({value})"#);
    }
    Ok(value)
}

fn integer_format(parts: &mut [Part], cpp: bool) -> (bool, u32) {
    let unsigned = if let Some(Part::Text(tail)) = parts.last_mut() {
        let (suffix, unsigned) = modern_suffix(tail, cpp)
            .map(|(digits, u)| (digits.len(), u))
            .unwrap_or_else(|| {
                let digits = tail.trim_end_matches(['u', 'U', 'l', 'L']).len();
                (digits, tail[digits..].contains(['u', 'U']))
            });
        tail.truncate(suffix);
        unsigned
    } else {
        false
    };
    let radix = match parts.first_mut() {
        Some(Part::Text(first)) if first.starts_with("0x") || first.starts_with("0X") => {
            first.drain(..2);
            16u32
        }
        Some(Part::Text(first)) if first.starts_with("0b") || first.starts_with("0B") => {
            first.drain(..2);
            2
        }
        Some(Part::Text(first)) if first.starts_with('0') => 8,
        _ => 10,
    };
    (unsigned, radix)
}

fn modern_suffix(text: &str, cpp: bool) -> Option<(&str, bool)> {
    let (rest, trailing_u) = text
        .strip_suffix(['u', 'U'])
        .map_or((text, false), |s| (s, true));
    let digits = if cpp {
        rest.strip_suffix(['z', 'Z'])?
    } else {
        rest.strip_suffix("wb")
            .or_else(|| rest.strip_suffix("WB"))?
    };
    if let Some(number) = digits.strip_suffix(['u', 'U']) {
        return (!trailing_u).then_some((number, true));
    }
    Some((digits, trailing_u))
}

fn width_factor(line: &str, radix: u32) -> String {
    let mut result = u64::from(radix).pow(10).to_string();
    for width in (1..10).rev() {
        let threshold = 10u64.pow(width);
        let factor = u64::from(radix).pow(width);
        result = format!("(({line}) < {threshold} ? {factor} : {result})");
    }
    result
}

fn converted(line: &str, radix: u32) -> String {
    if radix == 10 {
        return line.to_owned();
    }
    digits_expression(line, radix)
}

pub(super) fn digits_expression(line: &str, radix: u32) -> String {
    format!(r#""decimal digits"({radix}, {line})"#)
}
