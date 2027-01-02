//! A deliberately small TeX grammar for a text view. No macro expansion,
//! references to other documents, environments, commands or file access.

const DEPTH: usize = 12;
pub(super) const BYTES: usize = 1024;
const ATOMS: usize = 160;

#[derive(Debug)]
pub(super) enum Expression {
    Word(String),
    Row(Vec<Self>),
    Fraction(Box<Self>, Box<Self>),
    Root(Box<Self>),
    Bar(Box<Self>),
    Scripts {
        main: Box<Self>,
        above: Option<Box<Self>>,
        below: Option<Box<Self>>,
    },
}

pub(super) fn parse(text: &str) -> Option<Expression> {
    if text.len() > BYTES {
        return None;
    }
    let mut reader = Reader {
        rest: text,
        left: ATOMS,
    };
    let expr = reader.row(0)?;
    reader.rest.is_empty().then_some(expr)
}

struct Reader<'a> {
    rest: &'a str,
    left: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self) -> Option<char> {
        let c = self.rest.chars().next()?;
        self.rest = &self.rest[c.len_utf8()..];
        Some(c)
    }

    fn row(&mut self, depth: usize) -> Option<Expression> {
        let mut row = vec![];
        loop {
            self.rest = self.rest.trim_start();
            if self.rest.is_empty() || self.rest.starts_with('}') {
                break;
            }
            let main = self.atom(depth)?;
            let (mut above, mut below) = (None, None);
            loop {
                self.rest = self.rest.trim_start();
                let slot = if self.rest.starts_with('^') {
                    &mut above
                } else if self.rest.starts_with('_') {
                    &mut below
                } else {
                    break;
                };
                self.take()?;
                if slot.is_some() {
                    return None;
                }
                *slot = Some(Box::new(self.atom(depth + 1)?));
            }
            if above.is_some() || below.is_some() {
                row.push(Expression::Scripts {
                    main: Box::new(main),
                    above,
                    below,
                });
            } else if let Expression::Word(word) = main {
                if let Some(Expression::Word(last)) = row.last_mut() {
                    last.push_str(&word);
                } else {
                    row.push(Expression::Word(word))
                }
            } else {
                row.push(main);
            }
        }
        match row.len() {
            0 => None,
            1 => row.pop(),
            _ => Some(Expression::Row(row)),
        }
    }

    fn atom(&mut self, depth: usize) -> Option<Expression> {
        if depth >= DEPTH {
            return None;
        }
        self.left = self.left.checked_sub(1)?;
        self.rest = self.rest.trim_start();
        let symbol = self.take()?;
        let word = match symbol {
            '{' => {
                let group = self.row(depth + 1)?;
                self.rest = self.rest.strip_prefix('}')?;
                return Some(group);
            }
            '\\' => return self.command(depth),
            '$' | '}' | '^' | '_' | '&' | '%' | '#' | '\u{fffd}' => return None,
            '+' | '-' | '=' | '<' | '>' | '±' | '≤' | '≥' | '≠' | '≈' | '×' | '→' => {
                let sign = if symbol == '-' { '−' } else { symbol };
                format!("\u{2009}{sign}\u{2009}")
            }
            v if v.is_alphanumeric() || "()[]/.,:;!*|'~∂∞∑∫∏√π°·".contains(v) => {
                v.to_string()
            }
            _ => return None,
        };
        Some(Expression::Word(word))
    }

    fn braced_text(&mut self) -> Option<&'a str> {
        let (body, next) = self.rest.trim_start().strip_prefix('{')?.split_once('}')?;
        if body.is_empty() || body.contains(['{', '\\', '$', '\n', '\r']) {
            return None;
        }
        self.rest = next;
        Some(body)
    }

    fn command(&mut self, depth: usize) -> Option<Expression> {
        let bytes = self
            .rest
            .bytes()
            .take_while(u8::is_ascii_alphabetic)
            .count();
        let cmd = if bytes == 0 {
            match self.take()? {
                ' ' | ',' | ':' | ';' => return Some(Expression::Word("\u{2009}".into())),
                v @ ('{' | '}' | '%' | '#' | '_' | '&' | '|') => {
                    return Some(Expression::Word(v.to_string()));
                }
                _ => return None,
            }
        } else {
            let (word, rest) = self.rest.split_at(bytes);
            self.rest = rest;
            word
        };
        match cmd {
            "frac" | "dfrac" | "tfrac" => Some(Expression::Fraction(
                Box::new(self.atom(depth + 1)?),
                Box::new(self.atom(depth + 1)?),
            )),
            "sqrt" if !self.rest.trim_start().starts_with('[') => {
                Some(Expression::Root(Box::new(self.atom(depth + 1)?)))
            }
            "overline" | "bar" => Some(Expression::Bar(Box::new(self.atom(depth + 1)?))),
            "text" | "mathrm" | "operatorname" => {
                Some(Expression::Word(self.braced_text()?.to_owned()))
            }
            "mathbb" => Some(Expression::Word(
                match self.braced_text()? {
                    "C" => "ℂ",
                    "N" => "ℕ",
                    "P" => "ℙ",
                    "Q" => "ℚ",
                    "R" => "ℝ",
                    "Z" => "ℤ",
                    _ => return None,
                }
                .into(),
            )),
            "left" | "right" => {
                let delimiter = self.rest.trim_start();
                if !delimiter.starts_with(['[', ']', '(', ')', '|', '\\']) {
                    return None;
                }
                self.atom(depth + 1)
            }
            "sin" | "cos" | "tan" | "cot" | "arcsin" | "arccos" | "arctan" | "sinh" | "cosh"
            | "tanh" | "lim" | "log" | "ln" | "exp" | "min" | "max" | "det" | "sup" | "inf"
            | "gcd" | "arg" => Some(Expression::Word(format!("{cmd}\u{2009}"))),
            _ => Some(Expression::Word(symbol(cmd)?.to_owned())),
        }
    }
}

fn symbol(name: &str) -> Option<&'static str> {
    Some(match name {
        "alpha" => "α",
        "beta" => "β",
        "gamma" => "γ",
        "delta" => "δ",
        "epsilon" => "ϵ",
        "varepsilon" => "ε",
        "zeta" => "ζ",
        "eta" => "η",
        "theta" => "θ",
        "vartheta" => "ϑ",
        "iota" => "ι",
        "kappa" => "κ",
        "lambda" => "λ",
        "mu" => "μ",
        "nu" => "ν",
        "xi" => "ξ",
        "pi" => "π",
        "rho" => "ρ",
        "sigma" => "σ",
        "tau" => "τ",
        "upsilon" => "υ",
        "phi" => "ϕ",
        "varphi" => "φ",
        "chi" => "χ",
        "psi" => "ψ",
        "omega" => "ω",
        "Gamma" => "Γ",
        "Delta" => "Δ",
        "Theta" => "Θ",
        "Lambda" => "Λ",
        "Xi" => "Ξ",
        "Pi" => "Π",
        "Sigma" => "Σ",
        "Upsilon" => "Υ",
        "Phi" => "Φ",
        "Psi" => "Ψ",
        "Omega" => "Ω",
        "infty" => "∞",
        "partial" => "∂",
        "nabla" => "∇",
        "sum" => "∑",
        "prod" => "∏",
        "int" => "∫",
        "iint" => "∬",
        "oint" => "∮",
        "angle" => "∠",
        "circ" => "∘",
        "cdot" => " · ",
        "times" => " × ",
        "div" => " ÷ ",
        "pm" => " ± ",
        "mp" => " ∓ ",
        "neq" | "ne" => " ≠ ",
        "approx" => " ≈ ",
        "equiv" => " ≡ ",
        "leq" | "le" => " ≤ ",
        "geq" | "ge" => " ≥ ",
        "ll" => " ≪ ",
        "gg" => " ≫ ",
        "sim" => " ∼ ",
        "propto" => " ∝ ",
        "to" | "rightarrow" => " → ",
        "leftarrow" => " ← ",
        "Rightarrow" | "implies" => " ⇒ ",
        "Leftarrow" => " ⇐ ",
        "mapsto" => " ↦ ",
        "Leftrightarrow" | "iff" => " ⇔ ",
        "leftrightarrow" => " ↔ ",
        "forall" => "∀",
        "exists" => "∃",
        "in" => " ∈ ",
        "notin" => " ∉ ",
        "subset" => " ⊂ ",
        "subseteq" => " ⊆ ",
        "cup" => " ∪ ",
        "cap" => " ∩ ",
        "emptyset" | "varnothing" => "∅",
        "land" | "wedge" => " ∧ ",
        "lor" | "vee" => " ∨ ",
        "neg" => "¬",
        "langle" => "⟨",
        "rangle" => "⟩",
        "vert" | "lvert" | "rvert" => "|",
        "Vert" | "lVert" | "rVert" => "‖",
        "ldots" | "dots" => "…",
        "cdots" => "⋯",
        "quad" => "\u{2003}",
        "qquad" => "\u{2003}\u{2003}",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn groups_and_scripts_keep_their_own_baselines() {
        for expression in [
            r"x^2+y_i^3",
            r"\frac{-b\pm\sqrt{b^2-4ac}}{2a}",
            r"\sum_{i=1}^{n} x_i",
            r"\int_0^1\sin(x)\,dx",
            r"\left(\frac12\right) \in \mathbb{R}",
            r"\Delta y \approx \alpha\cdot\beta",
            r"\text{area}=\pi r^2",
        ] {
            assert!(parse(expression).is_some(), "{expression}");
        }
        let Some(Expression::Scripts {
            above: Some(a),
            below: Some(b),
            ..
        }) = parse("x^{12}_{ij}")
        else {
            panic!()
        };
        assert!(matches!(*a,Expression::Word(ref s) if s=="12"));
        assert!(matches!(*b,Expression::Word(ref s) if s=="ij"));
    }
    #[test]
    fn unfinished_and_unbounded_input_declines_the_whole_expression() {
        for input in [
            "",
            r"\foo",
            r"\input{shop}",
            r"\href{site}{x}",
            r"\newcommand{\x}{a}",
            r"\frac{1}",
            r"\sqrt[3]{x}",
            "x^",
            "x^1^2",
            "y_1_",
            r"\alpha{",
            "x_{",
            "x}",
            "{}",
            "$$",
        ] {
            assert!(parse(input).is_none(), "{input}");
        }
        assert!(parse(&format!("{}x{}", "{".repeat(DEPTH), "}".repeat(DEPTH))).is_none());
        assert!(parse(&"1".repeat(ATOMS + 1)).is_none());
        assert!(parse(&" ".repeat(BYTES + 1)).is_none());
    }
}
