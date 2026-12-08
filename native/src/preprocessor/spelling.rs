#[derive(Clone)]
pub(super) enum Part {
    Text(String),
    Decimal(String),
}

pub(super) enum Word {
    Text(String),
    Pasted(Vec<Part>),
}

impl Word {
    pub fn expression(self) -> Result<String, String> {
        match self {
            Self::Text(text) => Ok(text),
            Self::Pasted(parts) => render(parts),
        }
    }
}

fn render(mut parts: Vec<Part>) -> Result<String, String> {
    let (unsigned, radix) = integer_format(&mut parts);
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
    }
    Ok(value)
}

fn integer_format(parts: &mut [Part]) -> (bool, u32) {
    let unsigned = if let Some(Part::Text(tail)) = parts.last_mut() {
        let suffix = tail.trim_end_matches(['u', 'U', 'l', 'L', 'z', 'Z']).len();
        let unsigned = tail[suffix..].contains(['u', 'U']);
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
    let mut value = Vec::new();
    let mut valid = Vec::new();
    for pos in 0..10 {
        let place = u64::from(radix).pow(pos);
        let high = decimal_quotient(line, pos + 1);
        let low = decimal_quotient(line, pos);
        let digit = format!("(({low}) - 10 * ({high}))");
        value.push(format!("({digit} * {place})"));
        if radix < 10 {
            valid.push(format!("({digit} < {radix})"));
        }
    }
    let result = format!("({})", value.join(" + "));
    if valid.is_empty() {
        result
    } else {
        format!("(({}) ? {result} : (1 / 0))", valid.join(" && "))
    }
}

fn decimal_quotient(line: &str, power: u32) -> String {
    let n = format!("(({line}) & 4294967295)");
    if power == 0 {
        return n;
    }
    if power == 10 {
        return "0".into();
    }
    // After removing the factor 2^power the dividend fits in 32-power bits.
    // Rounding this reciprocal up adds less than 1/divisor before truncation.
    let divisor = 5u64.pow(power);
    let shift = 32 - power + divisor.next_power_of_two().ilog2();
    let multiplier = (1u64 << shift).div_ceil(divisor);
    format!("((({n} >> {power}) * {multiplier}) >> {shift})")
}
