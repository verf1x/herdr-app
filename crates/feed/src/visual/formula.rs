//! The expression language of herdr-kit 2566b4ce7b71f0618f932f6798fbb02423a8b470 (MIT).
//! Only scalar operations and local names. Branches are lazy; even skipped
//! branches must parse, and recursion and expanded strings have hard limits.

use super::{Result, Scope, Value, text, tr};

pub(super) enum Expr<'a> {
    Literal(Value),
    Name(&'a str),
    Call(&'a str, Vec<Self>),
    Unary(char, Box<Self>),
    Binary(&'a str, Box<Self>, Box<Self>),
    If(Box<Self>, Box<Self>, Box<Self>),
}

pub(super) fn truth(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.),
        Value::String(s) => !s.is_empty(),
        _ => false,
    }
}
pub(crate) fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Bool(b) => Some(u8::from(*b) as f64),
        Value::String(s) => s.trim().parse::<f64>().ok().filter(|n| n.is_finite()),
        _ => v.as_f64(),
    }
}
fn math(name: &str, args: &[f64]) -> Value {
    let n = match (name, args) {
        ("min", a) => a.iter().copied().fold(f64::INFINITY, f64::min),
        ("max", a) => a.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        ("abs", [v]) => v.abs(),
        ("sqrt", [v]) => v.sqrt(),
        ("exp", [v]) => v.exp(),
        ("ln", [v]) => v.ln(),
        ("log", [v]) => v.log10(),
        ("log2", [v]) => v.log2(),
        ("sin", [v]) => v.sin(),
        ("cos", [v]) => v.cos(),
        ("tan", [v]) => v.tan(),
        ("floor", [v]) => v.floor(),
        ("ceil", [v]) => v.ceil(),
        ("pow", [v, n]) => v.powf(*n),
        ("sign", [v]) => {
            if *v == 0. {
                0.
            } else {
                v.signum()
            }
        }
        ("clamp", [v, lo, hi]) => v.max(*lo).min(*hi),
        ("round", [v] | [v, _]) => {
            let k = 10f64.powf(*args.get(1).unwrap_or(&0.));
            (v * k + 0.5).floor() / k
        }
        _ => return Value::Null,
    };
    n.into()
}

impl<'a> Expr<'a> {
    pub(super) fn parse(text: &'a str) -> Result<Self> {
        if text.chars().count() > 500 {
            return Err(tr::FORMULA_TOO_LONG.get().into());
        }
        let mut p = Parser(text);
        let expr = p.expression(0, 1)?;
        if !p.0.trim().is_empty() {
            return Err(p.error());
        }
        Ok(expr)
    }
    pub(super) fn eval(&self, scope: &Scope, point: Option<(f64, usize)>) -> Result<Value> {
        use std::f64::consts::{E, PI};
        let run = |e: &Self| e.eval(scope, point);
        Ok(match self {
            Self::Literal(v) => v.clone(),
            Self::Name(k) => match (*k, point) {
                ("x", Some((x, _))) => x.into(),
                ("i", Some((_, i))) => i.into(),
                _ => match scope.get(*k) {
                    Some(v) => v.clone(),
                    None => match *k {
                        "pi" => PI.into(),
                        "e" => E.into(),
                        "true" => true.into(),
                        "false" => false.into(),
                        _ => return Err(format!("{} {k}", tr::UNKNOWN_NAME.get())),
                    },
                },
            },
            Self::If(cond, a, b) => run(if truth(&run(cond)?) { a } else { b })?,
            Self::Call(name, args) => {
                let mut values = Vec::with_capacity(args.len());
                for arg in args {
                    let Some(v) = number(&run(arg)?) else {
                        return Ok(Value::Null);
                    };
                    values.push(v);
                }
                math(name, &values)
            }
            Self::Unary(op, arg) => {
                let v = run(arg)?;
                match op {
                    '!' => (!truth(&v)).into(),
                    '-' => number(&v).map(|n| -n).into(),
                    _ => v,
                }
            }
            Self::Binary(op, left, right) => {
                let a = run(left)?;
                if *op == "&&" || *op == "||" {
                    return if truth(&a) == (*op == "&&") {
                        run(right)
                    } else {
                        Ok(a)
                    };
                }
                let b = run(right)?;
                if *op == "==" || *op == "!=" {
                    let same = if a.is_number() && b.is_number() {
                        a.as_f64() == b.as_f64()
                    } else {
                        a == b
                    };
                    return Ok((same == (*op == "==")).into());
                }
                if *op == "+" && (a.is_string() || b.is_string()) {
                    let s = text(&a) + &text(&b);
                    if s.len() > 8192 {
                        return Err(tr::TEXT_TOO_LONG.get().into());
                    }
                    return Ok(s.into());
                }
                if let (Some(a), Some(b)) = (a.as_str(), b.as_str()) {
                    match *op {
                        "<" => return Ok((a < b).into()),
                        ">" => return Ok((a > b).into()),
                        "<=" => return Ok((a <= b).into()),
                        ">=" => return Ok((a >= b).into()),
                        _ => {}
                    }
                }
                let (Some(a), Some(b)) = (number(&a), number(&b)) else {
                    return Ok(Value::Null);
                };
                match *op {
                    "+" => (a + b).into(),
                    "-" => (a - b).into(),
                    "*" => (a * b).into(),
                    "/" => (a / b).into(),
                    "%" => (a % b).into(),
                    "^" => a.powf(b).into(),
                    "<" => (a < b).into(),
                    ">" => (a > b).into(),
                    "<=" => (a <= b).into(),
                    _ => (a >= b).into(),
                }
            }
        })
    }
}

struct Parser<'a>(&'a str);
impl<'a> Parser<'a> {
    fn error(&self) -> String {
        format!(
            "{} «{}»",
            tr::INVALID_FORMULA_NEAR.get(),
            self.0.chars().take(20).collect::<String>()
        )
    }
    fn eat(&mut self, token: &str) -> bool {
        if let Some(rest) = self.0.trim_start().strip_prefix(token) {
            self.0 = rest;
            true
        } else {
            false
        }
    }
    fn need(&mut self, token: &str) -> Result<()> {
        if self.eat(token) {
            Ok(())
        } else {
            Err(format!("{} {token}", tr::EXPECTED.get()))
        }
    }
    fn expression(&mut self, min: u8, depth: u8) -> Result<Expr<'a>> {
        if depth > 40 {
            return Err(tr::FORMULA_NESTED_TOO_DEEP.get().into());
        }
        self.0 = self.0.trim_start();
        let s = self.0;
        let c = s.chars().next().ok_or_else(|| self.error())?;
        let mut left = match c {
            '+' | '-' | '!' => {
                self.0 = &s[1..];
                Expr::Unary(c, Box::new(self.expression(7, depth + 1)?))
            }
            '(' => {
                self.0 = &s[1..];
                let e = self.expression(0, depth + 1)?;
                self.need(")")?;
                e
            }
            '\'' | '"' => {
                let (v, rest) = s[1..].split_once(c).ok_or_else(|| self.error())?;
                self.0 = rest;
                Expr::Literal(v.into())
            }
            '0'..='9' | '.' => {
                let digits = |c: char| c.is_ascii_digit();
                let mut r = s.trim_start_matches(digits);
                if let Some(next) = r.strip_prefix('.') {
                    r = next.trim_start_matches(digits);
                }
                if let Some(next) = r.strip_prefix(['e', 'E']) {
                    r = next
                        .strip_prefix(['+', '-'])
                        .unwrap_or(next)
                        .trim_start_matches(digits);
                }
                let v = s[..s.len() - r.len()]
                    .parse::<f64>()
                    .map_err(|_| self.error())?;
                self.0 = r;
                Expr::Literal(v.into())
            }
            c if c == '_' || c.is_alphabetic() => {
                self.0 = s.trim_start_matches(|c: char| c == '_' || c.is_alphanumeric());
                let name = &s[..s.len() - self.0.len()];
                if self.eat("(") {
                    if !matches!(
                        name,
                        "min"
                            | "max"
                            | "abs"
                            | "sqrt"
                            | "exp"
                            | "ln"
                            | "log"
                            | "log2"
                            | "sin"
                            | "cos"
                            | "tan"
                            | "floor"
                            | "ceil"
                            | "round"
                            | "pow"
                            | "sign"
                            | "clamp"
                    ) {
                        return Err(format!("{} {name}", tr::UNKNOWN_FUNCTION.get()));
                    }
                    let mut args = Vec::new();
                    if !self.eat(")") {
                        loop {
                            args.push(self.expression(0, depth + 1)?);
                            if !self.eat(",") {
                                break;
                            }
                        }
                        self.need(")")?;
                    }
                    Expr::Call(name, args)
                } else {
                    Expr::Name(name)
                }
            }
            _ => return Err(self.error()),
        };
        loop {
            self.0 = self.0.trim_start();
            let ops = [
                ("||", 1),
                ("&&", 2),
                ("==", 3),
                ("!=", 3),
                ("<=", 4),
                (">=", 4),
                (">", 4),
                ("<", 4),
                ("+", 5),
                ("-", 5),
                ("*", 6),
                ("/", 6),
                ("%", 6),
                ("^", 8),
            ];
            let Some((op, prec)) = ops
                .into_iter()
                .find(|(op, p)| *p >= min && self.0.starts_with(op))
            else {
                break;
            };
            self.0 = &self.0[op.len()..];
            let right = self.expression(prec + u8::from(op != "^"), depth + 1)?;
            left = Expr::Binary(op, Box::new(left), Box::new(right));
        }
        if min == 0 && self.eat("?") {
            let yes = self.expression(0, depth + 1)?;
            self.need(":")?;
            let no = self.expression(0, depth + 1)?;
            left = Expr::If(Box::new(left), Box::new(yes), Box::new(no));
        }
        Ok(left)
    }
}
