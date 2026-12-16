mod side;

use super::tokens::character_values;
use side::{divide_or_rem, ite_bit, ite_bv, mul_const, SideConstraint, SideStore};
use smtlite::{Bv, Model, Solver};
use std::collections::BTreeMap;
use tree_sitter::{Node, Parser, Tree};

#[derive(Clone)]
pub(super) enum Expression {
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
    side: SideStore,
    inputs: BTreeMap<String, Bv>,
    ident_cache: BTreeMap<String, Value>,
    digits: BTreeMap<String, Vec<Bv>>,
    pub(super) csharp: bool,
    cpp: bool,
    parser: Parser,
    expressions: BTreeMap<String, (Expression, usize)>,
}

impl Environment {
    pub(super) fn new(language: &str) -> Result<Self, String> {
        Self::with_lazy(language, false)
    }

    pub(super) fn new_symbolic(language: &str) -> Result<Self, String> {
        Self::with_lazy(language, true)
    }

    fn with_lazy(language: &str, lazy: bool) -> Result<Self, String> {
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_c::LANGUAGE.into())
            .map_err(|e| e.to_string())?;
        Ok(Self {
            solver: Solver::new().with_max_clauses(500_000),
            side: SideStore::new(lazy),
            inputs: BTreeMap::new(),
            ident_cache: BTreeMap::new(),
            digits: BTreeMap::new(),
            csharp: language == "csharp",
            cpp: language == "cpp",
            parser,
            expressions: BTreeMap::new(),
        })
    }

    pub(super) fn small_nonneg_assumptions(&self, roots: &[Bv], zero_rem: bool) -> Vec<Bv> {
        self.side
            .small_nonneg_assumptions(&self.inputs, roots, zero_rem)
    }

    pub(super) fn relevant_side_indices(&self, roots: &[Bv]) -> Vec<usize> {
        self.side.relevant_indices(roots)
    }

    pub(super) fn refine_side_constraints(
        &self,
        relevant: &[usize],
        included: &mut [bool],
        model: &Model,
    ) -> Vec<Bv> {
        self.side.refine(relevant, included, model)
    }

    pub(super) fn side_constraints_count(&self) -> usize {
        self.side.len()
    }

    pub(super) fn parse_expression_with_depth(
        &mut self,
        text: &str,
    ) -> Result<(Expression, usize), String> {
        if let Some(entry) = self.expressions.get(text) {
            return Ok(entry.clone());
        }
        let entry = expression(&mut self.parser, text)?;
        self.expressions.insert(text.to_owned(), entry.clone());
        Ok(entry)
    }

    pub(super) fn identifier(
        &mut self,
        name: &str,
        model: Option<&Model>,
    ) -> Result<Value, String> {
        if model.is_none() {
            if let Some(cached) = self.ident_cache.get(name) {
                return Ok(cached.clone());
            }
        }
        let boolean = matches!(name, "true" | "false");
        if boolean && (self.cpp || self.csharp) {
            return Ok(Value::new(Bv::val(u64::from(name == "true"), 64), false));
        }
        let defined = self.symbol(&format!("defined {name}"), 1, model);
        if self.csharp {
            let val = Value::new(defined.zext(64), false);
            if model.is_none() {
                self.ident_cache.insert(name.to_owned(), val.clone());
            }
            return Ok(val);
        }
        let fallback = if name == "true" {
            self.identifier("__STDC_VERSION__", model)?
                .binary(">=", Value::new(Bv::val(202311, 64), false), self, true)?
                .bits
        } else {
            Bv::val(0, 64)
        };
        let bits = Bv::ite(&defined, &self.symbol(name, 64, model), &fallback);
        let val = Value {
            bits,
            unsigned: defined.and(&self.symbol(&format!("unsigned {name}"), 1, model)),
            expanded: Bv::val(1, 1),
            valid: Bv::val(1, 1),
        };
        if model.is_none() {
            self.ident_cache.insert(name.to_owned(), val.clone());
        }
        Ok(val)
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
            let mut vars = Vec::new();
            let mut constraints = Vec::new();
            for i in 0..10 {
                let digit = self
                    .side
                    .new_var(&mut self.solver, format!("decimal {i} {key}"), 4);
                vars.extend(digit.var_ids());
                constraints.push(digit.ult(&Bv::val(10, 4)));
                sum = sum.add(&mul_const(&digit.zext(64), 10u64.pow(i)));
                digits.push(digit);
            }
            constraints.push(sum.eq(&line.bits.extract(31, 0).zext(64)));
            self.side.add(
                &mut self.solver,
                SideConstraint {
                    vars,
                    watch_vars: Vec::new(),
                    divrem: None,
                    constraints,
                },
            );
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

    pub(super) fn symbol(&mut self, name: &str, width: u32, model: Option<&Model>) -> Bv {
        if let Some(model) = model {
            return Bv::val(model.get(name).unwrap_or(0), width);
        }
        if let Some(existing) = self.inputs.get(name) {
            return existing.clone();
        }
        let bv = self.side.new_var(&mut self.solver, name.to_owned(), width);
        self.inputs.insert(name.to_owned(), bv.clone());
        bv
    }
}

/// The deepest condition that `Expression::read`, `Expression::value`, and the solver follow on the
/// call stack; deeper ones would exhaust the Wasm stack, so they are an error.
pub(super) const MAX_EXPRESSION_DEPTH: usize = 1000;

fn expression(parser: &mut Parser, text: &str) -> Result<(Expression, usize), String> {
    let code = format!("#if {text}\n#endif\n");
    let (tree, tree_depth) = parse(parser, &code)?;
    let condition = tree
        .root_node()
        .named_child(0)
        .and_then(|n| n.child_by_field_name("condition"));
    if let Some(result) = condition
        .filter(|_| !tree.root_node().has_error())
        .and_then(|n| Expression::read(n, &code))
    {
        return Ok((result, tree_depth));
    }
    let code = format!("int f(void) {{ return {text}; }}");
    let (tree, tree_depth) = parse(parser, &code)?;
    let result = tree
        .root_node()
        .named_child(0)
        .and_then(|n| n.child_by_field_name("body"))
        .and_then(|n| n.named_child(0))
        .and_then(|n| n.named_child(0));
    result
        .filter(|_| !tree.root_node().has_error())
        .and_then(|node| Expression::read(node, &code))
        .map(|expr| (expr, tree_depth))
        .ok_or_else(|| format!("unsupported preprocessor expression: {text}"))
}

fn parse(parser: &mut Parser, code: &str) -> Result<(Tree, usize), String> {
    let tree = parser
        .parse(code.as_bytes())
        .ok_or("conditional expression parse failed")?;
    let tree_depth = depth(tree.root_node());
    if tree_depth > MAX_EXPRESSION_DEPTH {
        return Err(format!(
            "preprocessor condition nests deeper than {MAX_EXPRESSION_DEPTH} levels"
        ));
    }
    Ok((tree, tree_depth))
}

fn depth(root: Node<'_>) -> usize {
    let mut cursor = root.walk();
    let (mut current, mut deepest) = (0, 0);
    loop {
        if cursor.goto_first_child() {
            current += 1;
            deepest = deepest.max(current);
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return deepest;
            }
            current -= 1;
        }
    }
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
        path: Option<&mut Vec<Bv>>,
        evaluated: &mut BTreeMap<String, bool>,
    ) -> Result<Option<bool>, String> {
        if let Some(result) = evaluated.get(&text) {
            return Ok(Some(*result));
        }
        let (expr, _) = self.parse_expression_with_depth(&text)?;
        let result = concrete_select(&expr.value(self, Some(model))?)?;
        let Some(path) = path else {
            if let Some(value) = result {
                evaluated.insert(text, value);
            }
            return Ok(result);
        };
        let symbolic = expr.value(self, None)?;
        let valid_condition = symbolic.expanded.and(&symbolic.valid);
        if valid_condition.as_const() != Some(1) {
            path.push(if result.is_some() {
                valid_condition
            } else {
                valid_condition.not()
            });
        }
        let Some(concrete) = result else {
            return Ok(None);
        };
        let symbolic = symbolic.bits.ne(&Bv::val(0, 64));
        if let Some(value) = symbolic.as_const() {
            return Ok(Some(value != 0));
        }
        path.push(if concrete { symbolic } else { symbolic.not() });
        evaluated.insert(text, concrete);
        Ok(Some(concrete))
    }
}

fn concrete_select(concrete: &Value) -> Result<Option<bool>, String> {
    if concrete
        .expanded
        .and(&concrete.valid)
        .as_const()
        .ok_or("could not evaluate preprocessor arithmetic")?
        == 0
    {
        return Ok(None);
    }
    Ok(Some(
        concrete
            .bits
            .as_const()
            .ok_or("could not evaluate preprocessor condition")?
            != 0,
    ))
}

pub(super) trait Resolver {
    fn symbol(&mut self, env: &mut Environment, key: &str) -> Result<Value, String>;
    fn defined(&mut self, env: &mut Environment, key: &str) -> Result<Bv, String>;
}

struct DefaultResolver<'a>(Option<&'a Model>);

impl Resolver for DefaultResolver<'_> {
    fn symbol(&mut self, env: &mut Environment, key: &str) -> Result<Value, String> {
        env.identifier(key, self.0)
    }

    fn defined(&mut self, env: &mut Environment, key: &str) -> Result<Bv, String> {
        Ok(env.symbol(&format!("defined {key}"), 1, self.0))
    }
}

impl Expression {
    fn value(&self, env: &mut Environment, model: Option<&Model>) -> Result<Value, String> {
        self.eval_with(env, model, &mut DefaultResolver(model))
    }

    pub(super) fn eval_with(
        &self,
        env: &mut Environment,
        model: Option<&Model>,
        resolver: &mut impl Resolver,
    ) -> Result<Value, String> {
        self.eval_at(0, env, model, resolver)
    }

    // code-gauge-allow functionNcss -- each expression variant constructs its value and validity constraint together
    fn eval_at(
        &self,
        depth: usize,
        env: &mut Environment,
        model: Option<&Model>,
        resolver: &mut impl Resolver,
    ) -> Result<Value, String> {
        let zero = Bv::val(0, 64);
        match self {
            Self::Literal(value, unsigned) => Ok(Value::new(Bv::val(*value, 64), *unsigned)),
            Self::Multicharacter(key) => Ok(Value::new(env.symbol(key, 64, model), false)),
            Self::Defined(key) => Ok(Value::new(resolver.defined(env, key)?.zext(64), false)),
            Self::PastedInteger(arg) => {
                let mut value = arg.eval_at(depth + 1, env, model, resolver)?;
                value.unsigned = value.bits.extract(63, 63);
                Ok(value)
            }
            Self::Radix(radix, key, arg) => {
                let arg = arg.eval_at(depth + 1, env, model, resolver)?;
                Ok(env.radix_value(*radix, key, arg))
            }
            Self::ExternalCall(name, key) => {
                let mut value = env.identifier(key, model)?;
                value.expanded = env.symbol(&format!("defined {name}"), 1, model);
                Ok(value)
            }
            Self::Header(key) => Ok(Value::new(env.symbol(key, 1, model).zext(64), false)),
            Self::Attribute(key) => Ok(Value::new(env.symbol(key, 63, model).zext(64), false)),
            Self::Symbol(key) => resolver.symbol(env, key),
            Self::Unary(op, arg) => {
                let mut arg = arg.eval_at(depth + 1, env, model, resolver)?;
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
                let test = test.eval_at(depth + 1, env, model, resolver)?;
                let yes = yes.eval_at(depth + 1, env, model, resolver)?;
                let no = no.eval_at(depth + 1, env, model, resolver)?;
                let condition = test.bits.ne(&zero);
                Ok(Value {
                    bits: Bv::ite(&condition, &yes.bits, &no.bits),
                    unsigned: yes.unsigned.or(&no.unsigned),
                    expanded: test.expanded.and(&yes.expanded).and(&no.expanded),
                    valid: test.valid.and(&Bv::ite(&condition, &yes.valid, &no.valid)),
                })
            }
            Self::Binary(op, left, right) => {
                let lhs = left.eval_at(depth + 1, env, model, resolver)?;
                let rhs = right.eval_at(depth + 1, env, model, resolver)?;
                lhs.binary(op, rhs, env, depth < 64)
            }
        }
    }
}

#[derive(Clone)]
pub(super) struct Value {
    pub(super) bits: Bv,
    pub(super) unsigned: Bv,
    pub(super) expanded: Bv,
    pub(super) valid: Bv,
}

impl Value {
    pub(super) fn new(bits: Bv, unsigned: bool) -> Self {
        Self {
            bits,
            unsigned: Bv::val(u64::from(unsigned), 1),
            expanded: Bv::val(1, 1),
            valid: Bv::val(1, 1),
        }
    }

    pub(super) fn invalid() -> Self {
        Self {
            bits: Bv::val(0, 64),
            unsigned: Bv::val(0, 1),
            expanded: Bv::val(0, 1),
            valid: Bv::val(0, 1),
        }
    }

    pub(super) fn ite(cond: &Bv, yes: &Self, no: &Self) -> Self {
        match cond.as_const() {
            Some(1) => yes.clone(),
            Some(0) => no.clone(),
            _ => Self {
                bits: ite_bv(cond, &yes.bits, &no.bits),
                unsigned: ite_bit(cond, &yes.unsigned, &no.unsigned),
                expanded: ite_bit(cond, &yes.expanded, &no.expanded),
                valid: ite_bit(cond, &yes.valid, &no.valid),
            },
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
    fn binary(
        self,
        op: &str,
        rhs: Self,
        env: &mut Environment,
        expand_mul: bool,
    ) -> Result<Self, String> {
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
            "*" => match (a.as_const(), b.as_const()) {
                (Some(c), None)
                    if expand_mul && c.count_ones().min(c.wrapping_neg().count_ones()) <= 8 =>
                {
                    mul_const(&b, c)
                }
                (None, Some(c))
                    if expand_mul && c.count_ones().min(c.wrapping_neg().count_ones()) <= 8 =>
                {
                    mul_const(&a, c)
                }
                _ => a.mul(&b),
            },
            "/" | "%" => {
                valid = valid.and(&b.ne(&zero));
                divide_or_rem(op, &a, &b, &unsigned, &mut env.solver, &mut env.side)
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
