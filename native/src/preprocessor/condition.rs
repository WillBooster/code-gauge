use super::tokens::character_values;
use smtlite::{Bv, Model, Solver};
use std::collections::BTreeMap;
use tree_sitter::{Node, Parser};

#[derive(Clone)]
enum Expression {
    Literal(u64, bool),
    Conditional(Box<Self>, Box<Self>, Box<Self>),
    Symbol(String),
    Defined(String),
    Attribute(String),
    ExternalCall(String, String),
    Header(String),
    Multicharacter(String),
    PastedInteger(Box<Self>),
    Radix(u32, String, Box<Self>),
    Unary(String, Box<Self>),
    Binary(String, Box<Self>, Box<Self>),
}

pub(super) struct Environment {
    pub(super) solver: Solver,
    inputs: BTreeMap<String, Bv>,
    digits: BTreeMap<String, Vec<Bv>>,
    pub(super) csharp: bool,
    cpp: bool,
    parser: Parser,
    expressions: BTreeMap<String, Expression>,
}

impl Environment {
    pub(super) fn new(language: &str, held: &BTreeMap<String, bool>) -> Result<Self, String> {
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_c::LANGUAGE.into())
            .map_err(|e| e.to_string())?;
        Ok(Self {
            solver: Solver::new().with_max_clauses(500_000),
            inputs: held
                .iter()
                .map(|(name, v)| (format!("defined {name}"), Bv::val(u64::from(*v), 1)))
                .collect(),
            digits: BTreeMap::new(),
            csharp: language == "csharp",
            cpp: language == "cpp",
            parser,
            expressions: BTreeMap::new(),
        })
    }
    fn identifier(&mut self, name: &str, model: Option<&Model>) -> Result<Value, String> {
        let boolean = matches!(name, "true" | "false");
        if boolean && (self.cpp || self.csharp) {
            return Ok(Value::new(Bv::val(u64::from(name == "true"), 64), false));
        }
        let defined = self.symbol(&format!("defined {name}"), 1, model);
        if self.csharp {
            return Ok(Value::new(defined.zext(64), false));
        }
        let fallback = if name == "true" {
            self.identifier("__STDC_VERSION__", model)?
                .binary(">=", Value::new(Bv::val(202311, 64), false))?
                .bits
        } else {
            Bv::val(0, 64)
        };
        let bits = Bv::ite(&defined, &self.symbol(name, 64, model), &fallback);
        Ok(Value {
            bits,
            unsigned: defined.and(&self.symbol(&format!("unsigned {name}"), 1, model)),
            expanded: Bv::val(1, 1),
            valid: Bv::val(1, 1),
        })
    }

    fn radix_value(&mut self, radix: u32, key: &str, line: Value) -> Value {
        let digits = if let Some(number) = line.bits.as_const() {
            (0..10)
                .map(|i| Bv::val(number / 10u64.pow(i) % 10, 4))
                .collect()
        } else if let Some(digits) = self.digits.get(key) {
            digits.clone()
        } else {
            let mut sum = Bv::val(0, 64);
            let mut digits = Vec::new();
            for i in 0..10 {
                let digit = self.solver.var(&format!("decimal {i} {key}"), 4);
                self.solver.assert(digit.ult(&Bv::val(10, 4)));
                sum = sum.add(&digit.zext(64).mul(&Bv::val(10u64.pow(i), 64)));
                digits.push(digit);
            }
            self.solver
                .assert(sum.eq(&line.bits.extract(31, 0).zext(64)));
            self.digits.insert(key.into(), digits.clone());
            digits
        };
        let mut result = Value::new(Bv::val(0, 64), false);
        result.valid = line.valid;
        result.expanded = line.expanded;
        for (i, digit) in digits.iter().enumerate() {
            if radix < 10 {
                result.valid = result.valid.and(&digit.ult(&Bv::val(u64::from(radix), 4)));
            }
            result.bits = result
                .bits
                .add(&digit.zext(64).shl(i as u32 * radix.ilog2()));
        }
        result
    }

    fn symbol(&mut self, name: &str, width: u32, model: Option<&Model>) -> Bv {
        if let Some(value) = self.inputs.get(name).and_then(Bv::as_const) {
            return Bv::val(value, width);
        }
        if let Some(model) = model {
            return Bv::val(model.get(name).unwrap_or(0), width);
        }
        self.inputs
            .entry(name.to_owned())
            .or_insert_with(|| self.solver.var(name, width))
            .clone()
    }
}

fn expression(parser: &mut Parser, text: &str) -> Result<Expression, String> {
    let code = format!("#if {text}\n#endif\n");
    let tree = parser
        .parse(code.as_bytes())
        .ok_or("conditional expression parse failed")?;
    let condition = tree
        .root_node()
        .named_child(0)
        .and_then(|n| n.child_by_field_name("condition"));
    if let Some(result) = condition
        .filter(|_| !tree.root_node().has_error())
        .and_then(|n| Expression::read(n, &code))
    {
        return Ok(result);
    }
    let code = format!("int f(void) {{ return {text}; }}");
    let tree = parser
        .parse(code.as_bytes())
        .ok_or("conditional expression parse failed")?;
    let result = tree
        .root_node()
        .named_child(0)
        .and_then(|n| n.child_by_field_name("body"))
        .and_then(|n| n.named_child(0))
        .and_then(|n| n.named_child(0));
    result
        .filter(|_| !tree.root_node().has_error())
        .and_then(|node| Expression::read(node, &code))
        .ok_or_else(|| format!("unsupported preprocessor expression: {text}"))
}

impl Expression {
    fn read(node: Node<'_>, code: &str) -> Option<Self> {
        let text = |n: Node<'_>| &code[n.start_byte()..n.end_byte()];
        let child = |field: &str| Self::read(node.child_by_field_name(field)?, code).map(Box::new);
        Some(match node.kind() {
            "identifier" | "true" | "false" => Self::Symbol(text(node).into()),
            "char_literal" => return character_literal(text(node)),
            "number_literal" => return number_literal(text(node)),
            "preproc_defined" => Self::Defined(text(node.named_child(0)?).into()),
            "parenthesized_expression" => return Self::read(node.named_child(0)?, code),
            "unary_expression" => Self::Unary(
                text(node.child_by_field_name("operator")?).into(),
                child("argument")?,
            ),
            "binary_expression" => Self::Binary(
                text(node.child_by_field_name("operator")?).into(),
                child("left")?,
                child("right")?,
            ),
            "conditional_expression" => Self::Conditional(
                child("condition")?,
                child("consequence")?,
                child("alternative")?,
            ),
            "call_expression" => return Self::read_call(node, code),
            _ => return None,
        })
    }

    fn read_call(node: Node<'_>, code: &str) -> Option<Self> {
        let text = |n: Node<'_>| &code[n.byte_range()];
        let function = text(node.child_by_field_name("function")?);
        let args = node.child_by_field_name("arguments")?;
        let arg = args.named_child(0);
        Some(match function {
            "defined" => Self::Defined(text(arg?).into()),
            r#""external macro""# => Self::ExternalCall(
                text(arg?).into(),
                format!("external call {}", text(args.named_child(1)?)),
            ),
            r#""header available""# => Self::Header(text(arg?).into()),
            r#""attribute support""# => Self::Attribute(text(arg?).into()),
            r#""pasted integer""# => Self::PastedInteger(Box::new(Self::read(arg?, code)?)),
            r#""decimal digits""# => {
                let radix = text(arg?)
                    .parse()
                    .ok()
                    .filter(|r| matches!(r, 2 | 8 | 16))?;
                let line = args.named_child(1)?;
                Self::Radix(radix, text(line).into(), Box::new(Self::read(line, code)?))
            }
            _ => Self::Symbol(text(node).into()),
        })
    }
}
impl Environment {
    pub(super) fn select(
        &mut self,
        text: String,
        model: &Model,
        path: &mut Vec<Bv>,
        evaluated: &mut BTreeMap<String, bool>,
    ) -> Result<Option<bool>, String> {
        if let Some(result) = evaluated.get(&text) {
            return Ok(Some(*result));
        }
        if !self.expressions.contains_key(&text) {
            self.expressions
                .insert(text.clone(), expression(&mut self.parser, &text)?);
        }
        let expr = self.expressions[&text].clone();
        let symbolic = expr.value(self, None)?;
        let concrete = expr.value(self, Some(model))?;
        let valid_condition = symbolic.expanded.and(&symbolic.valid);
        if valid_condition.as_const() != Some(1) {
            let valid = concrete
                .expanded
                .and(&concrete.valid)
                .as_const()
                .ok_or("could not evaluate preprocessor arithmetic")?
                != 0;
            path.push(if valid {
                valid_condition
            } else {
                valid_condition.not()
            });
            if !valid {
                return Ok(None);
            }
        }
        let symbolic = symbolic.bits.ne(&Bv::val(0, 64));
        if let Some(value) = symbolic.as_const() {
            return Ok(Some(value != 0));
        }
        let concrete = concrete
            .bits
            .as_const()
            .ok_or("could not evaluate preprocessor condition")?
            != 0;
        path.push(if concrete { symbolic } else { symbolic.not() });
        evaluated.insert(text, concrete);
        Ok(Some(concrete))
    }
}
impl Expression {
    // code-gauge-allow functionNcss -- each expression variant constructs its value and validity constraint together
    fn value(&self, env: &mut Environment, model: Option<&Model>) -> Result<Value, String> {
        let zero = Bv::val(0, 64);
        match self {
            Self::Literal(value, unsigned) => Ok(Value::new(Bv::val(*value, 64), *unsigned)),
            Self::Multicharacter(key) => Ok(Value::new(env.symbol(key, 64, model), false)),
            Self::Defined(key) => Ok(Value::new(
                env.symbol(&format!("defined {key}"), 1, model).zext(64),
                false,
            )),
            Self::PastedInteger(arg) => {
                let mut value = arg.value(env, model)?;
                value.unsigned = value.bits.extract(63, 63);
                Ok(value)
            }
            Self::Radix(radix, key, arg) => {
                let arg = arg.value(env, model)?;
                Ok(env.radix_value(*radix, key, arg))
            }
            Self::ExternalCall(name, key) => {
                let mut value = env.identifier(key, model)?;
                value.expanded = env.symbol(&format!("defined {name}"), 1, model);
                Ok(value)
            }
            Self::Header(key) => Ok(Value::new(env.symbol(key, 1, model).zext(64), false)),
            Self::Attribute(key) => Ok(Value::new(env.symbol(key, 63, model).zext(64), false)),
            Self::Symbol(key) => env.identifier(key, model),
            Self::Unary(op, arg) => {
                let mut arg = arg.value(env, model)?;
                arg.bits = match op.as_str() {
                    "!" => {
                        arg.unsigned = Bv::val(0, 1);
                        arg.bits.eq(&zero).zext(64)
                    }
                    "~" => arg.bits.not(),
                    "-" => arg.bits.neg(),
                    "+" => arg.bits,
                    _ => return Err(format!("unsupported preprocessor operator {op}")),
                };
                Ok(arg)
            }
            Self::Conditional(test, yes, no) => {
                let test = test.value(env, model)?;
                let yes = yes.value(env, model)?;
                let no = no.value(env, model)?;
                let condition = test.bits.ne(&zero);
                Ok(Value {
                    bits: Bv::ite(&condition, &yes.bits, &no.bits),
                    unsigned: yes.unsigned.or(&no.unsigned),
                    expanded: test.expanded.and(&yes.expanded).and(&no.expanded),
                    valid: test.valid.and(&Bv::ite(&condition, &yes.valid, &no.valid)),
                })
            }
            Self::Binary(op, left, right) => {
                left.value(env, model)?.binary(op, right.value(env, model)?)
            }
        }
    }
}

struct Value {
    bits: Bv,
    unsigned: Bv,
    expanded: Bv,
    valid: Bv,
}

impl Value {
    fn new(bits: Bv, unsigned: bool) -> Self {
        Self {
            bits,
            unsigned: Bv::val(u64::from(unsigned), 1),
            expanded: Bv::val(1, 1),
            valid: Bv::val(1, 1),
        }
    }
    fn logical(self, op: &str, rhs: Self) -> Self {
        let zero = Bv::val(0, 64);
        let a = self.bits.ne(&zero);
        let b = rhs.bits.ne(&zero);
        let (bits, required) = if op == "&&" {
            (a.and(&b), a)
        } else {
            (a.or(&b), a.not())
        };
        Self {
            bits: bits.zext(64),
            expanded: self.expanded.and(&rhs.expanded),
            valid: self.valid.and(&required.implies(&rhs.valid)),
            unsigned: Bv::val(0, 1),
        }
    }
    // code-gauge-allow functionNcss -- each integer operator selects its signedness, result, and validity together
    fn binary(self, op: &str, rhs: Self) -> Result<Self, String> {
        if matches!(op, "&&" | "||") {
            return Ok(self.logical(op, rhs));
        }
        let (a, b) = (self.bits, rhs.bits);
        let zero = Bv::val(0, 64);
        let unsigned = self.unsigned.or(&rhs.unsigned);
        let mut valid = self.valid.and(&rhs.valid);
        let bits = match op {
            "==" | "!=" | ">" | ">=" | "<" | "<=" => Bv::ite(
                &unsigned,
                &compare(op, &a, &b, true),
                &compare(op, &a, &b, false),
            ),
            "+" => a.add(&b),
            "-" => a.sub(&b),
            "*" => a.mul(&b),
            "/" | "%" => {
                valid = valid.and(&b.ne(&zero));
                if op == "/" {
                    Bv::ite(&unsigned, &a.udiv(&b), &a.sdiv(&b))
                } else {
                    Bv::ite(&unsigned, &a.urem(&b), &a.srem(&b))
                }
            }
            "&" => a.and(&b),
            "|" => a.or(&b),
            "^" => a.xor(&b),
            "<<" | ">>" => {
                valid = valid.and(&b.ult(&Bv::val(64, 64)));
                if op == "<<" {
                    a.shl_var(&b)
                } else {
                    Bv::ite(&self.unsigned, &a.lshr_var(&b), &a.ashr_var(&b))
                }
            }
            _ => return Err(format!("unsupported preprocessor operator {op}")),
        };
        let sign = if bits.width() == 1 {
            Bv::val(0, 1)
        } else if matches!(op, "<<" | ">>") {
            self.unsigned
        } else {
            unsigned
        };
        Ok(Self {
            bits: bits.zext(64),
            unsigned: sign,
            expanded: self.expanded.and(&rhs.expanded),
            valid,
        })
    }
}

fn compare(op: &str, a: &Bv, b: &Bv, unsigned: bool) -> Bv {
    match (op, unsigned) {
        ("==", _) => a.eq(b),
        ("!=", _) => a.ne(b),
        (">", true) => a.ugt(b),
        (">", false) => a.sgt(b),
        (">=", true) => a.uge(b),
        (">=", false) => a.sge(b),
        ("<", true) => a.ult(b),
        ("<", false) => a.slt(b),
        ("<=", true) => a.ule(b),
        ("<=", false) => a.sle(b),
        _ => unreachable!("comparison operator"),
    }
}

fn number_literal(text: &str) -> Option<Expression> {
    let negative = text.starts_with('-');
    let text = text.strip_prefix(['+', '-']).unwrap_or(text);
    let number = text
        .trim_end_matches(['u', 'U', 'l', 'L'])
        .replace('\'', "");
    let value = if let Some(hex) = number
        .strip_prefix("0x")
        .or_else(|| number.strip_prefix("0X"))
    {
        u64::from_str_radix(hex, 16).ok()?
    } else if let Some(bin) = number
        .strip_prefix("0b")
        .or_else(|| number.strip_prefix("0B"))
    {
        u64::from_str_radix(bin, 2).ok()?
    } else if number.starts_with('0') && number.len() > 1 {
        u64::from_str_radix(&number, 8).ok()?
    } else {
        number.parse().ok()?
    };
    Some(Expression::Literal(
        if negative {
            value.wrapping_neg()
        } else {
            value
        },
        text.contains(['u', 'U']) || value > i64::MAX as u64,
    ))
}

fn character_literal(token: &str) -> Option<Expression> {
    let (prefix, quoted) = token.split_once('\'')?;
    let values = character_values(quoted.strip_suffix('\'')?)?;
    match values.as_slice() {
        [] => None,
        [value] => Some(Expression::Literal(*value, false)),
        _ => Some(Expression::Multicharacter(format!(
            "multichar {prefix} {values:?}"
        ))),
    }
}
