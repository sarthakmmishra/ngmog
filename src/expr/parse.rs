//! Expression parser: SPICE numbers (`2.2u`, `10meg`), vector names
//! (`v(out)`, `i(vdd)`, `v(x1.n<0>)`, `v1#branch`, `"odd name"`),
//! qualifiers (`tran1:v(out)`, `"run2.raw:ac1:v(out)"`), `v(a,b)`, function
//! calls, `+ - * / ^`, unary minus, and single-quoted string arguments.

use anyhow::{Result, bail};

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Num(f64),
    Str(String),
    /// Vector or definition name, possibly `plot:name` / `file:plot:name`.
    Name(String),
    Neg(Box<Expr>),
    Bin(char, Box<Expr>, Box<Expr>),
    Call(String, Vec<Expr>),
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Str(String),
    Name(String),
    Func(String),
    Op(char),
}

/// SPICE scale suffix at the start of `cs`: (multiplier, chars used). `meg` before `m`.
fn suffix(cs: &[char]) -> Option<(f64, usize)> {
    let l: String = cs.iter().take(3).flat_map(|c| c.to_lowercase()).collect();
    for (p, m) in [
        ("meg", 1e6),
        ("mil", 25.4e-6),
        ("t", 1e12),
        ("g", 1e9),
        ("k", 1e3),
        ("m", 1e-3),
        ("u", 1e-6),
        ("µ", 1e-6),
        ("n", 1e-9),
        ("p", 1e-12),
        ("f", 1e-15),
        ("a", 1e-18),
    ] {
        if l.starts_with(p) {
            return Some((m, p.chars().count()));
        }
    }
    None
}

impl std::fmt::Display for Tok {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Tok::Num(v) => write!(f, "number {v}"),
            Tok::Str(s) => write!(f, "'{s}'"),
            Tok::Name(n) => write!(f, "'{n}'"),
            Tok::Func(n) => write!(f, "'{n}('"),
            Tok::Op(c) => write!(f, "'{c}'"),
        }
    }
}

fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || "_.#<>[]$:@!".contains(c)
}

fn lex(src: &str, is_func: &dyn Fn(&str) -> bool) -> Result<Vec<Tok>> {
    let cs: Vec<char> = src.chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    while i < cs.len() {
        let c = cs[i];
        if c.is_whitespace() {
            i += 1;
        } else if c.is_ascii_digit() || (c == '.' && cs.get(i + 1).is_some_and(|d| d.is_ascii_digit())) {
            let start = i;
            while i < cs.len() && (cs[i].is_ascii_digit() || cs[i] == '.') {
                i += 1;
            }
            // exponent
            if i < cs.len() && (cs[i] == 'e' || cs[i] == 'E') {
                let mut j = i + 1;
                if j < cs.len() && (cs[j] == '+' || cs[j] == '-') {
                    j += 1;
                }
                if j < cs.len() && cs[j].is_ascii_digit() {
                    while j < cs.len() && cs[j].is_ascii_digit() {
                        j += 1;
                    }
                    i = j;
                }
            }
            let mut v: f64 = cs[start..i].iter().collect::<String>().parse()?;
            if let Some((m, n)) = suffix(&cs[i..]) {
                v *= m;
                i += n;
            }
            // Trailing unit letters are ignored like SPICE does (`10pF`, `1kHz`),
            // and so are the unit marks ngmog prints (`-3dB`, `62%`, `45°`, `2V·s`).
            while i < cs.len() && (cs[i].is_alphabetic() || "°%·".contains(cs[i])) {
                i += 1;
            }
            out.push(Tok::Num(v));
        } else if c == '"' || c == '\'' {
            let end = cs[i + 1..].iter().position(|&d| d == c).map(|p| p + i + 1);
            let Some(end) = end else { bail!("unterminated {c}") };
            let s: String = cs[i + 1..end].iter().collect();
            out.push(if c == '"' { Tok::Name(s) } else { Tok::Str(s) });
            i = end + 1;
        } else if is_name_char(c) {
            let start = i;
            while i < cs.len() && is_name_char(cs[i]) {
                i += 1;
            }
            let word: String = cs[start..i].iter().collect();
            if cs.get(i) == Some(&'(') {
                let bare = word.rsplit(':').next().unwrap_or(&word);
                if word.contains(':') || !is_func(bare) {
                    // v(...), i(...), plot:v(...): take the raw text up to the matching paren.
                    let mut depth = 0;
                    let mut j = i;
                    while j < cs.len() {
                        match cs[j] {
                            '(' => depth += 1,
                            ')' => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        }
                        j += 1;
                    }
                    if j >= cs.len() {
                        bail!("missing ')' after {word}");
                    }
                    let inner: String = cs[i + 1..j].iter().collect::<String>().trim().to_string();
                    i = j + 1;
                    let (qual, f) = match word.rsplit_once(':') {
                        Some((q, f)) => (format!("{q}:"), f.to_string()),
                        None => (String::new(), word.clone()),
                    };
                    // ngspice v(a,b) means v(a) - v(b).
                    if let Some((a, b)) = inner.split_once(',') {
                        out.push(Tok::Op('('));
                        out.push(Tok::Name(format!("{qual}{f}({})", a.trim())));
                        out.push(Tok::Op('-'));
                        out.push(Tok::Name(format!("{qual}{f}({})", b.trim())));
                        out.push(Tok::Op(')'));
                    } else {
                        out.push(Tok::Name(format!("{qual}{f}({inner})")));
                    }
                    continue;
                }
                out.push(Tok::Func(word));
            } else {
                out.push(Tok::Name(word));
            }
        } else if "+-*/^(),".contains(c) {
            out.push(Tok::Op(c));
            i += 1;
        } else if c == '=' {
            bail!("'=' is only for definitions at the start (name = expr); for .meas FIND/WHEN use value(w, x) or cross(w, level)");
        } else {
            bail!("unexpected character '{c}'");
        }
    }
    Ok(out)
}

struct P {
    t: Vec<Tok>,
    i: usize,
    /// Recursion depth; bounded so `((((...` cannot overflow the stack.
    depth: usize,
}

impl P {
    fn peek(&self) -> Option<&Tok> {
        self.t.get(self.i)
    }
    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(&Tok::Op(c)) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn expr(&mut self, min_bp: u8) -> Result<Expr> {
        self.depth += 1;
        if self.depth > 200 {
            bail!("expression nests too deeply");
        }
        let r = self.expr_inner(min_bp);
        self.depth -= 1;
        r
    }

    fn expr_inner(&mut self, min_bp: u8) -> Result<Expr> {
        let mut lhs = match self.t.get(self.i).cloned() {
            Some(Tok::Num(v)) => {
                self.i += 1;
                Expr::Num(v)
            }
            Some(Tok::Str(s)) => {
                self.i += 1;
                Expr::Str(s)
            }
            Some(Tok::Name(n)) => {
                self.i += 1;
                Expr::Name(n)
            }
            Some(Tok::Func(f)) => {
                self.i += 2; // name + '('
                let mut args = Vec::new();
                if !self.eat(')') {
                    loop {
                        args.push(self.expr(0)?);
                        if self.eat(')') {
                            break;
                        }
                        if !self.eat(',') {
                            match self.peek() {
                                Some(t) => bail!("expected ',' or ')' in {f}(...), found {t}"),
                                None => bail!("missing ')' to close {f}("),
                            }
                        }
                    }
                }
                Expr::Call(f.to_ascii_lowercase(), args)
            }
            Some(Tok::Op('(')) => {
                self.i += 1;
                let e = self.expr(0)?;
                if !self.eat(')') {
                    bail!("missing ')'");
                }
                e
            }
            Some(Tok::Op('-')) => {
                self.i += 1;
                Expr::Neg(Box::new(self.expr(5)?))
            }
            Some(Tok::Op('+')) => {
                self.i += 1;
                self.expr(5)?
            }
            Some(t) => bail!("unexpected {t}"),
            None => bail!("expression ends too early"),
        };
        loop {
            let op = match self.peek() {
                Some(Tok::Op(c)) if "+-*/^".contains(*c) => *c,
                _ => break,
            };
            // (left bp, right bp); ^ is right-associative and binds tighter than unary minus.
            let (l, r) = match op {
                '+' | '-' => (1, 2),
                '*' | '/' => (3, 4),
                _ => (8, 7),
            };
            if l < min_bp {
                break;
            }
            self.i += 1;
            let rhs = self.expr(r)?;
            lhs = Expr::Bin(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }
}

pub fn parse(src: &str, is_func: &dyn Fn(&str) -> bool) -> Result<Expr> {
    let t = lex(src, is_func)?;
    // Long operator chains build deep trees that are evaluated recursively.
    if t.len() > 10_000 {
        bail!("expression too long");
    }
    let mut p = P { t, i: 0, depth: 0 };
    let e = p.expr(0)?;
    if let Some(t) = p.t.get(p.i) {
        match t {
            Tok::Op(')') => bail!("unmatched ')'"),
            Tok::Op('(') => bail!("unexpected '(' after a value; to read a waveform at x use value(w, x)"),
            Tok::Name(n) if n.eq_ignore_ascii_case("at") => bail!("unexpected 'at'; to read a waveform at x use value(w, x)"),
            t => bail!("unexpected {t} after a complete expression (missing operator or comma?)"),
        }
    }
    Ok(e)
}

/// A plain (possibly negative) SPICE number such as `1.8`, `-40` or `2.2u`.
pub fn parse_number(s: &str) -> Option<f64> {
    match parse(s, &|_| false).ok()? {
        Expr::Num(v) => Some(v),
        Expr::Neg(b) => match *b {
            Expr::Num(v) => Some(-v),
            _ => None,
        },
        _ => None,
    }
}

/// Split `name = expr` definitions. Returns `(Some(name), expr)` or `(None, src)`.
pub fn split_def(src: &str) -> (Option<&str>, &str) {
    if let Some((l, r)) = src.split_once('=') {
        let l = l.trim();
        if !l.is_empty() && l.chars().all(|c| c.is_alphanumeric() || c == '_') && !l.starts_with(|c: char| c.is_ascii_digit()) {
            return (Some(l), r.trim());
        }
    }
    (None, src.trim())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn p(s: &str) -> Expr {
        parse(s, &|f| matches!(f, "db20" | "max" | "cross" | "deriv")).unwrap()
    }
    fn n(s: &str) -> Box<Expr> {
        Box::new(Expr::Name(s.into()))
    }

    #[test]
    fn numbers() {
        assert_eq!(p("2.2u"), Expr::Num(2.2e-6));
        assert_eq!(p("10meg"), Expr::Num(10e6));
        assert_eq!(p("1e3"), Expr::Num(1000.0));
        assert_eq!(p("10pF"), Expr::Num(10e-12));
        assert_eq!(p("1.5e-3k"), Expr::Num(1.5));
    }

    #[test]
    fn names_and_calls() {
        assert_eq!(p("v(x1.n<0>)"), Expr::Name("v(x1.n<0>)".into()));
        assert_eq!(p("tran1:v(out)"), Expr::Name("tran1:v(out)".into()));
        assert_eq!(p("\"run-2.raw:ac1:v(out)\""), Expr::Name("run-2.raw:ac1:v(out)".into()));
        assert_eq!(p("v1#branch"), Expr::Name("v1#branch".into()));
        assert_eq!(p("v(a, b)"), Expr::Bin('-', n("v(a)"), n("v(b)")));
        assert_eq!(p("db20(v(out)/v(in))"), Expr::Call("db20".into(), vec![Expr::Bin('/', n("v(out)"), n("v(in)"))]));
        assert_eq!(
            p("cross(v(o), 0.5, 1, 'rise')"),
            Expr::Call("cross".into(), vec![Expr::Name("v(o)".into()), Expr::Num(0.5), Expr::Num(1.0), Expr::Str("rise".into())])
        );
    }

    #[test]
    fn precedence() {
        // -2^2 = -(2^2); 1-2-3 = (1-2)-3; 2^3^2 = 2^(3^2)
        assert_eq!(p("-2^2"), Expr::Neg(Box::new(Expr::Bin('^', Box::new(Expr::Num(2.0)), Box::new(Expr::Num(2.0))))));
        assert_eq!(
            p("1-2-3"),
            Expr::Bin('-', Box::new(Expr::Bin('-', Box::new(Expr::Num(1.0)), Box::new(Expr::Num(2.0)))), Box::new(Expr::Num(3.0)))
        );
        assert_eq!(
            p("2^3^2"),
            Expr::Bin('^', Box::new(Expr::Num(2.0)), Box::new(Expr::Bin('^', Box::new(Expr::Num(3.0)), Box::new(Expr::Num(2.0)))))
        );
        assert!(parse("1 +", &|_| false).is_err());
        assert!(parse("(1", &|_| false).is_err());
        assert!(parse(&"(".repeat(5_000), &|_| false).is_err());
        assert!(parse(&"-".repeat(5_000), &|_| false).is_err());
    }

    #[test]
    fn defs() {
        assert_eq!(split_def("g = v(o)/v(i)"), (Some("g"), "v(o)/v(i)"));
        assert_eq!(split_def("v(o)"), (None, "v(o)"));
    }
}
