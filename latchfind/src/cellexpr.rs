//! `cell` rules: what a cell without a definition (or one the user replaces)
//! is, written by the user: a boolean expression per output, `open` or
//! `short` (see `config`). An expression becomes complementary CMOS
//! transistors in a generated subckt ([`build`]), so flat runs and `--hier`
//! read it like any other cell.

/// Generated supplies of expression cells: `.GLOBAL`, always supplies, high /
/// low from their bulk use (R2).
pub const VDD: &str = "%VDD";
pub const VSS: &str = "%VSS";
/// Generated MOS models (typed without the `nmos` / `pmos` rules).
pub const NMOS: &str = "%nch";
pub const PMOS: &str = "%pch";

/// A boolean expression over pin indices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expr {
    Const(bool),
    Pin(usize),
    Not(Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Xor(Box<Expr>, Box<Expr>),
}

/// What a `cell` rule makes of an instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Body {
    /// Not connected at all.
    Open,
    /// These pins (0-based positions; empty = all) are one net, the rest open.
    Short(Vec<usize>),
    /// (output pin, its expression); pins not named are not connected.
    Logic(Vec<(usize, Expr)>),
}

/// Parse a rule body: `[(P1 P2 ..)] open | short [PIN ..] | OUT = EXPR[; OUT = EXPR ..]`.
/// Returns the declared pins (empty when none) and the body. Pins in `short`
/// are names (needs the declaration) or 1-based positions.
pub fn parse_body(text: &str) -> Result<(Vec<String>, Body), String> {
    let mut t = text.trim();
    let mut pins: Vec<String> = vec![];
    if let Some(rest) = t.strip_prefix('(') {
        let (inside, after) = rest.split_once(')').ok_or("missing ')' after the pin list")?;
        pins = inside.split([' ', ',', '\t']).filter(|p| !p.is_empty()).map(str::to_string).collect();
        for (i, p) in pins.iter().enumerate() {
            if pins[..i].contains(p) {
                return Err(format!("pin {p} is listed twice"));
            }
        }
        t = after.trim();
    }
    let word = t.split_whitespace().next().unwrap_or("");
    if word == "open" && t.split_whitespace().count() == 1 {
        return Ok((pins, Body::Open));
    }
    if word == "short" {
        let mut idx = vec![];
        for p in t.split_whitespace().skip(1).flat_map(|w| w.split(',')).filter(|p| !p.is_empty()) {
            let k = match pins.iter().position(|q| q == p) {
                Some(k) => k,
                None => match p.parse::<usize>() {
                    Ok(n) if n >= 1 && (pins.is_empty() || n <= pins.len()) => n - 1,
                    _ => return Err(format!("short: no pin {p} (name it in the pin list, or give its position 1, 2, ..)")),
                },
            };
            if !idx.contains(&k) {
                idx.push(k);
            }
        }
        if idx.len() == 1 {
            return Err("short needs two pins or more (none: all pins)".into());
        }
        return Ok((pins, Body::Short(idx)));
    }
    if pins.is_empty() {
        return Err("expected open, short, or (pins) OUT = expression".into());
    }
    let mut outs: Vec<(usize, Expr)> = vec![];
    for part in t.split(';').map(str::trim).filter(|p| !p.is_empty()) {
        let (o, e) = part.split_once('=').ok_or(format!("expected OUT = expression: {part}"))?;
        let o = o.trim();
        let oi = pins.iter().position(|p| p == o).ok_or(format!("output {o} is not in the pin list"))?;
        if outs.iter().any(|x| x.0 == oi) {
            return Err(format!("output {o} is given twice"));
        }
        outs.push((oi, parse_expr(e, &pins)?));
    }
    if outs.is_empty() {
        return Err("no output given (OUT = expression)".into());
    }
    Ok((pins, Body::Logic(outs)))
}

/// `!` / `~` not, `&` / `*` and, `|` / `+` or, `^` xor, `0` / `1`,
/// parentheses; names are pins.
pub fn parse_expr(text: &str, pins: &[String]) -> Result<Expr, String> {
    let mut toks: Vec<String> = vec![];
    let mut cur = String::new();
    for c in text.chars() {
        if "!~&*|+^()".contains(c) || c.is_whitespace() {
            if !cur.is_empty() {
                toks.push(std::mem::take(&mut cur));
            }
            if !c.is_whitespace() {
                toks.push(c.to_string());
            }
        } else {
            cur.push(c);
        }
    }
    if !cur.is_empty() {
        toks.push(cur);
    }
    struct P<'a> {
        t: Vec<String>,
        i: usize,
        pins: &'a [String],
    }
    impl P<'_> {
        fn peek(&self) -> Option<&str> {
            self.t.get(self.i).map(String::as_str)
        }
        fn or(&mut self) -> Result<Expr, String> {
            let mut a = self.xor()?;
            while matches!(self.peek(), Some("|" | "+")) {
                self.i += 1;
                a = Expr::Or(Box::new(a), Box::new(self.xor()?));
            }
            Ok(a)
        }
        fn xor(&mut self) -> Result<Expr, String> {
            let mut a = self.and()?;
            while self.peek() == Some("^") {
                self.i += 1;
                a = Expr::Xor(Box::new(a), Box::new(self.and()?));
            }
            Ok(a)
        }
        fn and(&mut self) -> Result<Expr, String> {
            let mut a = self.unary()?;
            while matches!(self.peek(), Some("&" | "*")) {
                self.i += 1;
                a = Expr::And(Box::new(a), Box::new(self.unary()?));
            }
            Ok(a)
        }
        fn unary(&mut self) -> Result<Expr, String> {
            match self.peek() {
                Some("!" | "~") => {
                    self.i += 1;
                    Ok(Expr::Not(Box::new(self.unary()?)))
                }
                Some("(") => {
                    self.i += 1;
                    let e = self.or()?;
                    if self.peek() != Some(")") {
                        return Err("missing ')'".into());
                    }
                    self.i += 1;
                    Ok(e)
                }
                Some("0") => {
                    self.i += 1;
                    Ok(Expr::Const(false))
                }
                Some("1") => {
                    self.i += 1;
                    Ok(Expr::Const(true))
                }
                Some(n) if !"&*|+^)".contains(n) => {
                    let k = self.pins.iter().position(|p| p == n).ok_or(format!("{n} is not in the pin list"))?;
                    self.i += 1;
                    Ok(Expr::Pin(k))
                }
                Some(o) => Err(format!("unexpected {o}")),
                None => Err("expression ends early".into()),
            }
        }
    }
    let mut p = P { t: toks, i: 0, pins };
    let e = p.or()?;
    if let Some(x) = p.peek() {
        return Err(format!("unexpected {x}"));
    }
    Ok(e)
}

/// Negation normal form: literals (pin, inverted) under and / or.
#[derive(Debug, Clone)]
enum Nnf {
    Const(bool),
    Lit(usize, bool),
    And(Vec<Nnf>),
    Or(Vec<Nnf>),
}

fn nnf(e: &Expr, neg: bool) -> Nnf {
    let join = |and: bool, a: Nnf, b: Nnf| -> Nnf {
        // constants fold; nested same operators flatten
        match (and, a, b) {
            (true, Nnf::Const(false), _) | (true, _, Nnf::Const(false)) => Nnf::Const(false),
            (false, Nnf::Const(true), _) | (false, _, Nnf::Const(true)) => Nnf::Const(true),
            (_, Nnf::Const(_), x) | (_, x, Nnf::Const(_)) => x,
            (true, a, b) => {
                let mut v = vec![];
                for x in [a, b] {
                    match x {
                        Nnf::And(w) => v.extend(w),
                        x => v.push(x),
                    }
                }
                Nnf::And(v)
            }
            (false, a, b) => {
                let mut v = vec![];
                for x in [a, b] {
                    match x {
                        Nnf::Or(w) => v.extend(w),
                        x => v.push(x),
                    }
                }
                Nnf::Or(v)
            }
        }
    };
    match e {
        Expr::Const(c) => Nnf::Const(*c != neg),
        Expr::Pin(k) => Nnf::Lit(*k, neg),
        Expr::Not(x) => nnf(x, !neg),
        // De Morgan: a negated and is an or of negations
        Expr::And(a, b) => join(!neg, nnf(a, neg), nnf(b, neg)),
        Expr::Or(a, b) => join(neg, nnf(a, neg), nnf(b, neg)),
        Expr::Xor(a, b) => {
            // a ^ b = a&!b | !a&b ; !(a ^ b) = a&b | !a&!b
            let l = join(true, nnf(a, false), nnf(b, !neg));
            let r = join(true, nnf(a, true), nnf(b, neg));
            join(false, l, r)
        }
    }
}

fn neg_lits(n: &Nnf, out: &mut Vec<usize>) {
    match n {
        Nnf::Lit(k, true) if !out.contains(k) => out.push(*k),
        Nnf::And(v) | Nnf::Or(v) => v.iter().for_each(|x| neg_lits(x, out)),
        _ => {}
    }
}

/// One MOS: (PMOS?, drain, gate, source, bulk).
pub type Mos = (bool, String, String, String, String);

/// Complementary CMOS for the outputs of `body` (a [`Body::Logic`]): per
/// output either one stage driving the pin with the complement network of
/// `!f`, or a stage for `f` followed by an inverter, whichever needs fewer
/// inverted inputs (each inverted pin gets one shared inverter). Internal
/// nets start with `%`. All MOS are equal (sizes are never used).
pub fn build(pins: &[String], outs: &[(usize, Expr)]) -> Vec<Mos> {
    let mut b = Builder { pins, dev: vec![], n: 0, inv: vec![] };
    for (o, e) in outs {
        let (direct, two) = (nnf(e, true), nnf(e, false));
        let (mut a, mut c) = (vec![], vec![]);
        neg_lits(&direct, &mut a);
        neg_lits(&two, &mut c);
        let new = |v: &Vec<usize>, b: &Builder| v.iter().filter(|k| !b.inv.iter().any(|x| x.0 == **k)).count();
        let out = pins[*o].clone();
        if new(&a, &b) <= new(&c, &b) + 1 {
            b.stage(&direct, &out);
        } else {
            let m = b.fresh();
            b.stage(&two, &m);
            b.dev.push((true, out.clone(), m.clone(), VDD.into(), VDD.into()));
            b.dev.push((false, out, m, VSS.into(), VSS.into()));
        }
    }
    b.dev
}

struct Builder<'a> {
    pins: &'a [String],
    dev: Vec<Mos>,
    n: usize,
    /// (pin, its inverted net)
    inv: Vec<(usize, String)>,
}

impl Builder<'_> {
    fn fresh(&mut self) -> String {
        self.n += 1;
        format!("%n{}", self.n)
    }

    fn lit(&mut self, k: usize, neg: bool) -> String {
        if !neg {
            return self.pins[k].clone();
        }
        if let Some(x) = self.inv.iter().find(|x| x.0 == k) {
            return x.1.clone();
        }
        let o = format!("%inv{}", self.inv.len());
        let p = self.pins[k].clone();
        self.dev.push((true, o.clone(), p.clone(), VDD.into(), VDD.into()));
        self.dev.push((false, o.clone(), p, VSS.into(), VSS.into()));
        self.inv.push((k, o.clone()));
        o
    }

    /// `out` = !h: NMOS network of h to VSS, PMOS dual network to VDD.
    fn stage(&mut self, h: &Nnf, out: &str) {
        if let Nnf::Const(c) = h {
            // h constant: out is tied to !h by an always-on device
            if *c {
                self.dev.push((false, out.into(), VDD.into(), VSS.into(), VSS.into()));
            } else {
                self.dev.push((true, out.into(), VSS.into(), VDD.into(), VDD.into()));
            }
            return;
        }
        self.net(h, out, VSS, false);
        self.net(h, out, VDD, true);
    }

    /// Conducts between `a` and `b` when h (NMOS, `p` false) or when !h
    /// (PMOS, the dual: and in parallel, or in series).
    fn net(&mut self, h: &Nnf, a: &str, b: &str, p: bool) {
        match h {
            Nnf::Const(_) => {}
            Nnf::Lit(k, neg) => {
                let g = self.lit(*k, *neg);
                let bulk = if p { VDD } else { VSS };
                self.dev.push((p, a.into(), g, b.into(), bulk.into()));
            }
            Nnf::And(v) | Nnf::Or(v) => {
                let series = matches!(h, Nnf::And(_)) != p;
                if series {
                    let mut from = a.to_string();
                    for (i, x) in v.iter().enumerate() {
                        let to = if i + 1 == v.len() { b.to_string() } else { self.fresh() };
                        self.net(x, &from, &to, p);
                        from = to;
                    }
                } else {
                    for x in v {
                        self.net(x, a, b, p);
                    }
                }
            }
        }
    }
}

/// Value of `e` with pin values `v` (for tests).
pub fn eval(e: &Expr, v: &dyn Fn(usize) -> bool) -> bool {
    match e {
        Expr::Const(c) => *c,
        Expr::Pin(k) => v(*k),
        Expr::Not(x) => !eval(x, v),
        Expr::And(a, b) => eval(a, v) && eval(b, v),
        Expr::Or(a, b) => eval(a, v) || eval(b, v),
        Expr::Xor(a, b) => eval(a, v) != eval(b, v),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pins(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn bodies() {
        assert_eq!(parse_body("open").unwrap(), (vec![], Body::Open));
        assert_eq!(parse_body("short").unwrap(), (vec![], Body::Short(vec![])));
        assert_eq!(parse_body("(T1 T2 T3) short T1 T3").unwrap().1, Body::Short(vec![0, 2]));
        assert_eq!(parse_body("short 1 3").unwrap().1, Body::Short(vec![0, 2]));
        let (p, b) = parse_body("(A B Y VDD VSS) Y = !(A & B)").unwrap();
        assert_eq!(p, pins("A B Y VDD VSS"));
        assert!(matches!(b, Body::Logic(ref v) if v.len() == 1 && v[0].0 == 2));
        assert!(parse_body("Y = A").is_err(), "an expression needs the pin list");
        assert!(parse_body("(A Y) Z = A").is_err());
        assert!(parse_body("(A Y) Y = B").is_err());
        assert!(parse_body("(A Y) Y = A &").is_err());
        assert!(parse_body("(A A) open").is_err());
        assert!(parse_body("(A B) short A").is_err());
    }

    #[test]
    fn precedence() {
        let p = pins("A B C");
        let e = parse_expr("!A & B | C ^ A", &p).unwrap();
        // (!A & B) | (C ^ A)
        for r in 0..8usize {
            let v = |k: usize| r >> k & 1 == 1;
            assert_eq!(eval(&e, &v), (!v(0) && v(1)) || (v(2) != v(0)));
        }
    }

    /// Switch-level value of every net of `dev` with the pin values given
    /// (equal-strength MOS; None on a fight or a floating net).
    fn solve(dev: &[Mos], pins: &[String], v: &[bool]) -> std::collections::HashMap<String, Option<bool>> {
        use std::collections::HashMap;
        let mut val: HashMap<String, Option<bool>> = HashMap::new();
        for (k, p) in pins.iter().enumerate() {
            val.insert(p.clone(), Some(v[k]));
        }
        val.insert(VDD.into(), Some(true));
        val.insert(VSS.into(), Some(false));
        for _ in 0..dev.len() + 2 {
            // nets joined by conducting devices; a group driven by a rail or pin takes its value
            let mut groups: Vec<Vec<String>> = vec![];
            let find = |n: &str, groups: &mut Vec<Vec<String>>| -> usize {
                if let Some(i) = groups.iter().position(|g| g.iter().any(|x| x == n)) {
                    i
                } else {
                    groups.push(vec![n.to_string()]);
                    groups.len() - 1
                }
            };
            for (p, d, g, s, _) in dev {
                let on = match val.get(g).copied().flatten() {
                    Some(x) => x != *p,
                    None => false,
                };
                let (a, b) = (find(d, &mut groups), find(s, &mut groups));
                if on && a != b {
                    let (lo, hi) = (a.min(b), a.max(b));
                    let h = groups.remove(hi);
                    groups[lo].extend(h);
                }
            }
            let mut next = val.clone();
            for g in &groups {
                let fixed: Vec<bool> = g.iter().filter(|n| *n == VDD || *n == VSS || pins.contains(n)).filter_map(|n| val.get(n).copied().flatten()).collect();
                let x = if fixed.is_empty() { None } else if fixed.iter().all(|&b| b == fixed[0]) { Some(fixed[0]) } else { None };
                for n in g {
                    if !pins.contains(n) && n != VDD && n != VSS {
                        next.insert(n.clone(), x);
                    }
                }
            }
            val = next;
        }
        val
    }

    #[test]
    fn transistors_compute_the_expression() {
        // inputs are the first pins, the outputs the last; every input combination
        for (decl, outs) in [
            ("A Y", "Y = A"),
            ("A Y", "Y = !A"),
            ("A B Y", "Y = !(A & B)"),
            ("A B Y", "Y = A & B"),
            ("A B Y", "Y = A ^ B"),
            ("A B Y", "Y = !(A ^ B)"),
            ("A B C Y", "Y = A & !B | C"),
            ("S A B Y", "Y = S & A | !S & B"),
            ("A B C D Y Z", "Y = !(A | B) & (C + D); Z = A * ~D"),
            ("A Y", "Y = 1"),
            ("A Y", "Y = A & 0"),
        ] {
            let (pins, body) = parse_body(&format!("({decl}) {outs}")).unwrap();
            let Body::Logic(o) = body else { panic!() };
            let dev = build(&pins, &o);
            let ni = pins.len() - o.len();
            for r in 0..1usize << ni {
                let v: Vec<bool> = (0..ni).map(|k| r >> k & 1 == 1).collect();
                let got = solve(&dev, &pins[..ni], &v);
                for (oi, e) in &o {
                    let want = eval(e, &|k| v[k]);
                    assert_eq!(got.get(&pins[*oi]).copied().flatten(), Some(want), "{decl}: {outs} at {v:?}");
                }
            }
        }
    }
}
