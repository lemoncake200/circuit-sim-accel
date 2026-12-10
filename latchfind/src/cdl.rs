//! Minimal CDL reader + flattener.
//!
//! Only *structure* is extracted, plus the names that user-given rules in
//! `config::Config` interpret (supply nets, MOS model -> N/P, standard cells).
//! No other name is ever looked at by the analysis.
//!
//! Supported: `.SUBCKT/.ENDS`, `.GLOBAL`, `.PARAM`, `+` continuation (comment
//! and blank lines may sit between), `*` full-line comments, `$` inline
//! comments (a `$` at the line start or after white space, outside quotes, up to
//! the end of the line; a `$` inside a name such as `net$1` is part of the
//! name), `M` (d g s b model params), `R`, `C`, `X` (master after `/`, `/ M` or
//! `/M`, or last), `$PINS pin=net ...` (instance pins by name), bus ports
//! `A<3:0>` (expanded to ordered bits `A<3>..A<0>`, also in instance node lists),
//! a UTF-8 byte order mark, CRLF line ends, white space around `=`.
//!
//! Sizes: `W`, `L`, `M` (multiplier) on `M` lines; `M` on an `X` instance
//! multiplies every device under it (flattening). A value may be a number with
//! an engineering suffix or an expression (quoted or not) over `.PARAM` values
//! and the subckt's own parameter defaults (`.SUBCKT name ports k=v` or
//! `PARAM: k=v`). Sizes are read and kept but no judgment uses them
//! (device sizes never decide a result); parameter values on an instance line
//! (`XI1 a y INV wn=0.2u`) therefore change nothing, except resistance keys
//! (see [`Library::apply_cells`]). A value that cannot be evaluated is
//! warned.
//!
//! Node `0` is the SPICE ground: global, and a supply. A `.GLOBAL` net that is
//! not supply-named and is used inside a subckt without being its port is
//! threaded through the hierarchy as an extra port (see
//! [`Library::thread_globals`]), so that per-cell analysis (`--hier`) keeps it
//! connected.
//!
//! Metal straps / EM resistors: an `X` line carrying an `Rt=` parameter is a
//! resistor, not an instance. `Rt >= 10T` is an open (dropped); a smaller value
//! is a short, and its two nets are merged into one (the lowest net id, i.e. the
//! highest-level spelling, names the merged net; the other spellings still
//! resolve through `Flat::net`). In a subckt made only of `Rt` resistors (an
//! EM / metal option cell) every closed strap is a short, except the
//! unselected inputs of a selector (see [`Library::resolve_selectors`]).
//! An unparseable `Rt` becomes an ordinary finite resistor.
//! The same threshold opens a resistor: an `R` line whose value (positional,
//! `R=` / `Rt=` / `res=` / `resistance=` / `value=`, or an expression) is 10T
//! or more, and an `X` line of any pin count with such a resistance-like
//! parameter (`R`, `Rt`, `res`, `resistance`; a metal option cell), are
//! dropped (counted in one warning). Cell names are not looked at.
//!
//! A MOS with drain == source is a MOS capacitor and is recorded as a `Cap`
//! between gate and drain.
//!
//! An `X` line with exactly four nodes whose master is not a defined subckt but
//! matches a `nmos` / `pmos` rule (e.g. `XM1 d g s b pmos_model l=..`, the
//! nettran style) is read as a MOS, like an `M` line. Decided only through
//! those rules, after all files are read (see [`parse_all`]).
//!
//! Not read, and counted in one warning each (never silently): other element
//! letters (`D`, `Q`, `L`, `V`, `I`, `E`..`H`, ...), dot directives other than
//! the above (`.MODEL`, `.OPTION(S)`, `.END`, `.INCLUDE` are handled or
//! harmless), malformed lines (skipped), a `.ENDS` with no open subckt (nested
//! `.SUBCKT` definitions are not supported), subckts with nothing inside that
//! are instantiated.

use crate::config::Config;
use crate::fx::FxHashMap;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DevKind {
    Mos,
    Res,
    Cap,
}

#[derive(Clone, Debug)]
pub struct Device {
    /// Hierarchical instance path, for reporting only.
    pub name: String,
    pub kind: DevKind,
    /// Mos: [d, g, s, b]; Res/Cap: [a, b]
    pub pins: Vec<u32>,
    pub w: f64,
    pub l: f64,
    /// MOS model name (only interpreted through `Config::model_is_p`).
    pub model: Name,
}

#[derive(Default, Debug)]
pub struct Flat {
    pub net_names: Vec<String>,
    pub is_supply: Vec<bool>,
    pub devices: Vec<Device>,
    pub top_ports: Vec<u32>,
    /// Every subckt instance in the flattened hierarchy (depth-first order).
    pub instances: Vec<Instance>,
    /// Black-boxed instances (not flattened): hub net id + the instance index in `instances`.
    pub blackboxes: Vec<(u32, usize)>,
    /// Instances left closed by `Library::flatten_with` (not flattened; index in `instances`).
    pub closed: Vec<usize>,
    /// Instances of an undefined master, or whose pin count differs from the
    /// master's ports (index in `instances`; ports connected by position, read
    /// as black boxes: each is also in `blackboxes`). `Library::warnings`
    /// lists them once.
    pub unresolved: Vec<usize>,
    /// Instances of subckts matching `std_cell` patterns: (instance path, master, gate type).
    pub std_cells: Vec<(String, String, String)>,
    /// Names of nets merged away by `Rt` shorts -> the surviving net id.
    pub aliases: FxHashMap<String, u32>,
    /// A cell analyzed alone below the run's top (`--hier`): its ports join
    /// nets of the parent, so a black box inside may be what drives one.
    pub sub_level: bool,
}

/// Answer of the `flatten_with` predicate for one instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Open {
    /// keep closed (ports only)
    No,
    /// expand this level; ask again for each child
    Yes,
    /// expand the whole subtree
    All,
}

/// `Rt` at or above this is an open strap (same threshold as circuit-kb).
pub const RT_OPEN: f64 = 1e13;

/// [`Library::rail_masks`] bits: a supply net on a PMOS / NMOS bulk, on a
/// PMOS / NMOS source or drain (not counting a MOS with both ends on supplies).
pub const RAIL_BULK_P: u8 = 1;
pub const RAIL_BULK_N: u8 = 2;
pub const RAIL_CHAN_P: u8 = 4;
pub const RAIL_CHAN_N: u8 = 8;
/// A `rail_high` / `rail_low` rule matches the net's original name.
pub const RAIL_USER_H: u8 = 16;
pub const RAIL_USER_L: u8 = 32;

/// R2 from [`Library::rail_masks`] bits: a `rail_high` / `rail_low` rule
/// first (both: not known); then high on PMOS bulks only, low on NMOS bulks
/// only; on no bulk, high on PMOS sources only, low on NMOS sources only;
/// otherwise not known.
pub fn rail_of_mask(m: u8) -> Option<bool> {
    match m & (RAIL_USER_H | RAIL_USER_L) {
        RAIL_USER_H => return Some(true),
        RAIL_USER_L => return Some(false),
        0 => {}
        _ => return None,
    }
    match (m & (RAIL_BULK_P | RAIL_BULK_N), m & (RAIL_CHAN_P | RAIL_CHAN_N)) {
        (RAIL_BULK_P, _) => Some(true),
        (RAIL_BULK_N, _) => Some(false),
        (0, RAIL_CHAN_P) => Some(true),
        (0, RAIL_CHAN_N) => Some(false),
        _ => None,
    }
}

/// See [`Library::rail_masks`].
#[derive(Debug, Default, Clone)]
pub struct RailMasks {
    /// master (`""` = outside any subckt) -> supply net name -> bits
    pub nets: FxHashMap<String, FxHashMap<String, u8>>,
    /// `.GLOBAL` nets (and `0`) by name -> bits
    pub global: FxHashMap<String, u8>,
    /// master -> which ports are supplies (by original name: every instance
    /// connects the port to a supply); see [`Library::flatten_level`]
    pub ports: FxHashMap<String, Vec<bool>>,
}

impl RailMasks {
    /// Bits of net `name` of a level built from `master` (`None` = outside any
    /// subckt), whose opened instances are `inst` (path -> master): a name
    /// `path/net` is looked up in that instance's master.
    pub fn of(&self, master: Option<&str>, inst: &FxHashMap<&str, &str>, name: &str) -> Option<u8> {
        if let Some(&b) = self.global.get(name) {
            return Some(b);
        }
        match name.rsplit_once('/') {
            Some((path, n)) => self.nets.get(*inst.get(path)?)?.get(n).copied(),
            None => self.nets.get(master.unwrap_or(""))?.get(name).copied(),
        }
    }
}


#[derive(Debug, Clone)]
pub struct Instance {
    /// Hierarchical path, e.g. "XA/XB".
    pub path: String,
    pub master: String,
    /// (master port name, flat net id), in port order.
    pub ports: Vec<(Name, u32)>,
}

impl Flat {
    /// Joins top ports that one net outside connects (`--hier`: a cell whose
    /// parent ties two of its ports together): for each (k, j), port k's net
    /// becomes port j's everywhere; port k's own net is left without
    /// connections (its name still resolves to port j's net).
    pub fn join_ports(&mut self, pairs: &[(u16, u16)]) {
        for &(k, j) in pairs {
            let (Some(&from), Some(&to)) = (self.top_ports.get(k as usize), self.top_ports.get(j as usize)) else {
                continue;
            };
            if from == to || self.is_supply[from as usize] || self.is_supply[to as usize] {
                continue;
            }
            let re = |x: &mut u32| {
                if *x == from {
                    *x = to;
                }
            };
            for d in &mut self.devices {
                d.pins.iter_mut().for_each(re);
            }
            for i in &mut self.instances {
                i.ports.iter_mut().for_each(|p| re(&mut p.1));
            }
            for b in &mut self.blackboxes {
                re(&mut b.0);
            }
            self.top_ports.iter_mut().for_each(re);
            self.aliases.values_mut().for_each(re);
            self.aliases.insert(self.net_names[from as usize].clone(), to);
        }
    }

    pub fn net(&self, name: &str) -> Option<u32> {
        self.net_names
            .iter()
            .position(|n| n == name)
            .map(|i| i as u32)
            .or_else(|| self.aliases.get(name).copied())
    }
    pub fn name(&self, n: u32) -> &str {
        &self.net_names[n as usize]
    }
}


#[derive(Debug, Clone)]
enum Elem {
    Dev { name: Name, kind: DevKind, nodes: Vec<Name>, w: f64, l: f64, model: Name },
    /// `wl`: (w * m, l) from the parameters when the line has exactly four
    /// nodes, kept so that an `X` MOS (master matching a model rule) can become
    /// a device in [`Library::resolve_x_mos`].
    /// `m`: the instance multiplier (`M=`), applied to every device under it
    /// when flattening. `pins`: pin names when the line connects by name
    /// (`$PINS`), parallel to `nodes`; put in port order by [`Library::finish`].
    /// `params`: parameter values given on the line other than `M`, as one
    /// interned text `k=v k=v` (lower-case keys; the same set on many instances
    /// is stored once); listed for undefined masters.
    Inst { name: Name, nodes: Vec<Name>, master: Name, wl: Option<(f64, f64)>, m: f64, pins: Option<Box<[Name]>>, params: Option<Name> },
    /// `X` with `Rt=`: a strap, closed (short) when rt < RT_OPEN. `cell ..
    /// short` rules also make straps (rt 0), after the selector rule.
    Strap { a: Name, b: Name, rt: f64 },
}

/// `A<3:0>` -> A<3>, A<2>, A<1>, A<0>; anything else unchanged.
pub fn expand_bus(tok: &str) -> Vec<String> {
    let parsed = (|| {
        let (base, rest) = tok.split_once('<')?;
        let (a, b) = rest.strip_suffix('>')?.split_once(':')?;
        Some((base, a.trim().parse::<i64>().ok()?, b.trim().parse::<i64>().ok()?))
    })();
    match parsed {
        Some((base, a, b)) if (a - b).abs() < 1 << 20 => {
            let step = if a <= b { 1 } else { -1 };
            let mut v = vec![];
            let mut i = a;
            loop {
                v.push(format!("{base}<{i}>"));
                if i == b {
                    break;
                }
                i += step;
            }
            v
        }
        _ => vec![tok.to_string()],
    }
}

#[derive(Debug, Clone, Default)]
struct Subckt {
    ports: Vec<Name>,
    elems: Vec<Elem>,
    /// Parameter defaults (`k=v` on `.SUBCKT`, `.PARAM` inside), lower-case keys.
    params: Vec<(String, String)>,
    /// Sizes not given as plain numbers: (index in `elems`, expressions),
    /// evaluated by [`Library::eval_sizes`].
    exprs: Vec<(u32, Box<SizeExpr>)>,
}

/// `W` / `L` / `M` (and `nfin` / `nf`) of one line as written, when one of them
/// is not a plain number.
#[derive(Debug, Clone, Default)]
struct SizeExpr {
    w: Option<String>,
    l: Option<String>,
    m: Option<String>,
    nfin: Option<String>,
    nf: Option<String>,
    /// resistance of an `R` line or a two-node `X` line with `R=`: at or
    /// above [`RT_OPEN`] the element is dropped (open)
    r: Option<String>,
}

/// Counts of what the reader skipped or guessed, for one warning line each.
#[derive(Debug, Default)]
struct ParseStats {
    /// element letter -> (lines, first example)
    ignored: std::collections::BTreeMap<char, (usize, String)>,
    /// dot directive -> (lines, first example)
    directives: std::collections::BTreeMap<String, (usize, String)>,
    /// malformed lines: (count, first examples)
    bad: (usize, Vec<String>),
    stray_ends: (usize, String),
    /// MOS with no `W` (nfin used / nothing), first example
    no_w: (usize, String),
    nfin_w: (usize, String),
    orphan_plus: usize,
    /// sizes that could not be evaluated: (count, first example)
    size_fail: (usize, String),
    /// elements of 10T or more, read as open: (count, first examples)
    open_res: (usize, Vec<String>),
}

impl ParseStats {
    /// An element of 10T or more (`CELL/NAME`, value as written): open.
    fn count_10t(&mut self, owner: &str, name: &str, value: &str) {
        self.open_res.0 += 1;
        if self.open_res.1.len() < 5 {
            self.open_res.1.push(format!("{owner}/{name}={value}"));
        }
    }
}

/// Value of parameter `n` (lower case): the subckt's own default first, then
/// `.PARAM`; a value may refer to other parameters.
fn lookup(n: &str, local: &HashMap<String, String>, global: &HashMap<String, String>, depth: usize) -> Option<f64> {
    if depth > 32 {
        return None;
    }
    let v = local.get(n).or_else(|| global.get(n))?;
    eval_expr(v, &|x| lookup(x, local, global, depth + 1))
}

#[derive(Debug, Default)]
pub struct Library {
    subckts: HashMap<String, Subckt>,
    order: Vec<String>,
    top_elems: Vec<Elem>,
    top_exprs: Vec<(u32, Box<SizeExpr>)>,
    globals: Vec<String>,
    /// `.PARAM` values outside any subckt, lower-case keys (later wins).
    params: Vec<(String, String)>,
    stats: ParseStats,
    /// Netlist problems found while reading (`parse_all` / `Library::finish`):
    /// undefined masters, pin-count mismatches, duplicate or unterminated
    /// subckts, recursive instances. The run goes on; these are for the user.
    pub warnings: Vec<String>,
}

/// A number with an optional engineering suffix (`1u`, `0.5um`, `2MEG`, `1e-6`,
/// `3mil`): the whole text must be one number. `None` for anything else (an
/// expression or a parameter name; see [`eval_expr`]).
pub fn parse_eng(s: &str) -> Option<f64> {
    let t = s.trim().as_bytes();
    match number(t, 0) {
        Some((v, end)) if end == t.len() => Some(v),
        _ => None,
    }
}

/// Number at `b[i..]`: digits, `.`, exponent, then letters as a unit suffix.
/// Returns the value and the end index.
fn number(b: &[u8], mut i: usize) -> Option<(f64, usize)> {
    let start = i;
    while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'.') {
        i += 1;
    }
    if i == start || !b[start..i].iter().any(|c| c.is_ascii_digit()) {
        return None;
    }
    // exponent only when digits follow (`1e-6`, not `1meg`)
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let mut j = i + 1;
        if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
            j += 1;
        }
        if j < b.len() && b[j].is_ascii_digit() {
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            i = j;
        }
    }
    let v: f64 = std::str::from_utf8(&b[start..i]).ok()?.parse().ok()?;
    let s0 = i;
    while i < b.len() && (b[i].is_ascii_alphabetic() || b[i] == b'_') {
        i += 1;
    }
    let suf = std::str::from_utf8(&b[s0..i]).ok()?.to_ascii_lowercase();
    let m = if suf.starts_with("meg") {
        1e6
    } else if suf.starts_with("mil") {
        25.4e-6
    } else {
        match suf.chars().next() {
            Some('a') => 1e-18,
            Some('f') => 1e-15,
            Some('p') => 1e-12,
            Some('n') => 1e-9,
            Some('u') => 1e-6,
            Some('m') => 1e-3,
            Some('k') => 1e3,
            Some('x') => 1e6,
            Some('g') => 1e9,
            Some('t') => 1e12,
            // unit-only suffix (`1F`... is femto above; `5V`, `2s`, `1ohm`)
            _ => 1.0,
        }
    };
    Some((v * m, i))
}

/// Evaluate a SPICE parameter expression: numbers with suffixes, names looked
/// up by `env` (case-insensitive: lower-case is passed), `+ - * / ^ **`,
/// parentheses, unary minus, and `min max abs sqrt pow exp log int floor ceil`.
/// Surrounding quotes or braces are dropped. `None` when anything is unknown.
pub fn eval_expr(s: &str, env: &dyn Fn(&str) -> Option<f64>) -> Option<f64> {
    let s = s.trim();
    let s = s.strip_prefix(['\'', '"', '{']).unwrap_or(s);
    let s = s.strip_suffix(['\'', '"', '}']).unwrap_or(s);
    let mut p = Ex { b: s.as_bytes(), i: 0, env, depth: 0 };
    let v = p.sum()?;
    p.ws();
    (p.i == p.b.len() && v.is_finite()).then_some(v)
}

struct Ex<'a> {
    b: &'a [u8],
    i: usize,
    env: &'a dyn Fn(&str) -> Option<f64>,
    depth: usize,
}

impl Ex<'_> {
    fn ws(&mut self) {
        while self.i < self.b.len() && self.b[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }
    fn eat(&mut self, c: &[u8]) -> bool {
        self.ws();
        if self.b[self.i..].starts_with(c) {
            self.i += c.len();
            true
        } else {
            false
        }
    }
    fn sum(&mut self) -> Option<f64> {
        self.depth += 1;
        if self.depth > 64 {
            return None;
        }
        let mut v = self.prod()?;
        loop {
            if self.eat(b"+") {
                v += self.prod()?;
            } else if self.eat(b"-") {
                v -= self.prod()?;
            } else {
                self.depth -= 1;
                return Some(v);
            }
        }
    }
    fn prod(&mut self) -> Option<f64> {
        let mut v = self.pow()?;
        loop {
            self.ws();
            if self.b[self.i..].starts_with(b"**") {
                return Some(v);
            }
            if self.eat(b"*") {
                v *= self.pow()?;
            } else if self.eat(b"/") {
                v /= self.pow()?;
            } else {
                return Some(v);
            }
        }
    }
    fn pow(&mut self) -> Option<f64> {
        let v = self.unary()?;
        if self.eat(b"**") || self.eat(b"^") {
            return Some(v.powf(self.pow()?));
        }
        Some(v)
    }
    fn unary(&mut self) -> Option<f64> {
        if self.eat(b"-") {
            return Some(-self.unary()?);
        }
        if self.eat(b"+") {
            return self.unary();
        }
        self.atom()
    }
    fn atom(&mut self) -> Option<f64> {
        self.ws();
        if self.eat(b"(") {
            let v = self.sum()?;
            return self.eat(b")").then_some(v);
        }
        let c = *self.b.get(self.i)?;
        if c.is_ascii_digit() || c == b'.' {
            let (v, end) = number(self.b, self.i)?;
            self.i = end;
            return Some(v);
        }
        if !(c.is_ascii_alphabetic() || c == b'_') {
            return None;
        }
        let st = self.i;
        while self.i < self.b.len() && (self.b[self.i].is_ascii_alphanumeric() || self.b[self.i] == b'_' || self.b[self.i] == b'.') {
            self.i += 1;
        }
        let name = std::str::from_utf8(&self.b[st..self.i]).ok()?.to_ascii_lowercase();
        if self.eat(b"(") {
            let mut args = vec![self.sum()?];
            while self.eat(b",") {
                args.push(self.sum()?);
            }
            if !self.eat(b")") {
                return None;
            }
            let a = args[0];
            return match (name.as_str(), args.len()) {
                ("min", 2) => Some(a.min(args[1])),
                ("max", 2) => Some(a.max(args[1])),
                ("pow" | "pwr", 2) => Some(a.powf(args[1])),
                ("abs", 1) => Some(a.abs()),
                ("sqrt", 1) => Some(a.sqrt()),
                ("exp", 1) => Some(a.exp()),
                ("log" | "ln", 1) => Some(a.ln()),
                ("log10", 1) => Some(a.log10()),
                ("int", 1) => Some(a.trunc()),
                ("floor", 1) => Some(a.floor()),
                ("ceil", 1) => Some(a.ceil()),
                _ => None,
            };
        }
        (self.env)(&name)
    }
}

impl Library {
    /// Parse one netlist text into the library. The text is cut at line
    /// boundaries into chunks of about [`PARSE_CHUNK`] bytes that are tokenized
    /// on all cores; the results are then assembled in order (same result as a
    /// sequential parse).
    pub fn parse(&mut self, text: &str) -> Result<(), String> {
        self.parse_chunked(text, PARSE_CHUNK)
    }

    fn parse_chunked(&mut self, text: &str, target: usize) -> Result<(), String> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let chunks = split_chunks(text, target);
        let parsed = par_map(&chunks, |c| {
            let mut it = Interner::default();
            let (lines, orphans) = logical_lines(c);
            (lines.iter().map(|l| parse_line(l, &mut it)).collect::<Vec<Line>>(), orphans)
        });
        let mut cur: Option<(String, Subckt)> = None;
        for (part, orphans) in parsed {
            self.stats.orphan_plus += orphans;
            for line in part {
                let owner = |cur: &Option<(String, Subckt)>| cur.as_ref().map_or("(top)".to_string(), |c| c.0.clone());
                match line {
                    Line::Skip => {}
                    Line::Subckt(name, ports, params) => {
                        if let Some((n, s)) = cur.take() {
                            self.warnings.push(format!("subckt {n}: no .ENDS before .SUBCKT {name} (closed there)"));
                            self.add_subckt(n, s);
                        }
                        cur = Some((name, Subckt { ports, params, ..Default::default() }))
                    }
                    Line::Ends => match cur.take() {
                        Some((n, s)) => self.add_subckt(n, s),
                        None => {
                            let e = &mut self.stats.stray_ends;
                            if e.0 == 0 {
                                e.1 = format!("after {}", self.order.last().map_or("(start)", |s| s.as_str()));
                            }
                            e.0 += 1;
                        }
                    },
                    Line::Global(g) => self.globals.extend(g),
                    Line::Param(kv) => match &mut cur {
                        Some((_, s)) => s.params.extend(kv),
                        None => self.params.extend(kv),
                    },
                    Line::Elem(e, x, flags) => {
                        let o = if flags != 0 { owner(&cur) } else { String::new() };
                        let (elems, exprs) = match &mut cur {
                            Some((_, s)) => (&mut s.elems, &mut s.exprs),
                            None => (&mut self.top_elems, &mut self.top_exprs),
                        };
                        if flags != 0 {
                            let name = match &e {
                                Elem::Dev { name, .. } | Elem::Inst { name, .. } => name.to_string(),
                                Elem::Strap { .. } => String::new(),
                            };
                            let st = if flags & NO_W != 0 { &mut self.stats.no_w } else { &mut self.stats.nfin_w };
                            if st.0 == 0 {
                                st.1 = format!("{o}/{name}");
                            }
                            st.0 += 1;
                        }
                        if let Some(x) = x {
                            exprs.push((elems.len() as u32, x));
                        }
                        elems.push(e);
                    }
                    Line::Ignored(c, ex) => {
                        let o = owner(&cur);
                        self.stats.ignored.entry(c).or_insert_with(|| (0, format!("{o}/{ex}"))).0 += 1;
                    }
                    Line::Directive(d, ex) => {
                        let o = owner(&cur);
                        self.stats.directives.entry(d).or_insert_with(|| (0, format!("in {o}: {ex}"))).0 += 1;
                    }
                    Line::Big(name, value, e) => {
                        let o = owner(&cur);
                        if matches!(e, Elem::Strap { .. }) {
                            match &mut cur {
                                Some((_, s)) => s.elems.push(e.clone()),
                                None => self.top_elems.push(e.clone()),
                            }
                        }
                        self.stats.count_10t(&o, &name, &value);
                    }
                    Line::Bad(m) => {
                        let o = owner(&cur);
                        let b = &mut self.stats.bad;
                        b.0 += 1;
                        if b.1.len() < 3 {
                            b.1.push(format!("in {o}: {m}"));
                        }
                    }
                }
            }
        }
        if let Some((n, s)) = cur.take() {
            self.warnings.push(format!("subckt {n}: file ends without .ENDS (closed there)"));
            self.add_subckt(n, s);
        }
        Ok(())
    }

    fn add_subckt(&mut self, n: String, s: Subckt) {
        if self.subckts.insert(n.clone(), s).is_some() {
            self.warnings.push(format!("subckt {n} defined twice: the later definition is used"));
        } else {
            self.order.push(n);
        }
    }

    /// Evaluate the sizes kept as text by the reader (called by [`parse_all`]
    /// first): parameter names and expressions in `W` / `L` / `M` / `nfin` /
    /// `nf`, with the subckt's parameter defaults and `.PARAM` values. A size that
    /// cannot be evaluated is left out (`W`, `L`, `M` = 1) and counted.
    pub fn eval_sizes(&mut self) {
        let global: HashMap<String, String> = self.params.iter().cloned().collect();
        let owners: Vec<Option<String>> = self.order.iter().cloned().map(Some).chain(std::iter::once(None)).collect();
        let mut fail = std::mem::take(&mut self.stats.size_fail);
        for owner in &owners {
            let (elems, exprs, local) = match owner {
                Some(o) => {
                    let s = self.subckts.get_mut(o).expect("listed subckt");
                    (&mut s.elems, s.exprs.clone(), s.params.iter().cloned().collect::<HashMap<String, String>>())
                }
                None => (&mut self.top_elems, std::mem::take(&mut self.top_exprs), HashMap::new()),
            };
            let mut drop_: Vec<(usize, String)> = vec![];
            for (k, x) in &exprs {
                let k = *k;
                let mut bad: Vec<String> = vec![];
                let mut ev = |key: &str, o: &Option<String>| -> Option<f64> {
                    let t = o.as_ref()?;
                    let v = eval_expr(t, &|n| lookup(n, &local, &global, 0));
                    if v.is_none() {
                        bad.push(format!("{key}={t}"));
                    }
                    v
                };
                let (w, l, m, nfin, nf) = (ev("W", &x.w), ev("L", &x.l), ev("M", &x.m), ev("nfin", &x.nfin), ev("nf", &x.nf));
                if ev("R", &x.r).is_some_and(|r| r >= RT_OPEN) {
                    drop_.push((k as usize, x.r.clone().unwrap_or_default()));
                }
                let (sw, sl) = size_of(w, l, m, nfin, nf);
                let e = &mut elems[k as usize];
                if !bad.is_empty() {
                    if fail.0 == 0 {
                        let name = match e {
                            Elem::Dev { name, .. } | Elem::Inst { name, .. } => name.to_string(),
                            Elem::Strap { .. } => String::new(),
                        };
                        fail.1 = format!("{}/{name} {}", owner.as_deref().unwrap_or("(top)"), bad.join(" "));
                    }
                    fail.0 += 1;
                }
                match e {
                    Elem::Dev { w, l, .. } => (*w, *l) = (sw, sl),
                    Elem::Inst { wl, m: im, .. } => {
                        if wl.is_some() {
                            *wl = Some((sw, sl));
                        }
                        if x.m.is_some() {
                            *im = m.filter(|&m| m > 0.0).unwrap_or(1.0);
                        }
                    }
                    Elem::Strap { .. } => {}
                }
            }
            if let Some(o) = owner {
                // element indices after the drops below
                let s = self.subckts.get_mut(o).expect("listed subckt");
                s.exprs.retain(|(k, _)| !drop_.iter().any(|d| d.0 == *k as usize));
                for (k, _) in s.exprs.iter_mut() {
                    *k -= drop_.iter().filter(|d| d.0 < *k as usize).count() as u32;
                }
            }
            let elems = match owner {
                Some(o) => &mut self.subckts.get_mut(o).expect("listed subckt").elems,
                None => &mut self.top_elems,
            };
            let o = owner.clone().unwrap_or_else(|| "(top)".into());
            for (k, value) in drop_.into_iter().rev() {
                let e = elems.remove(k);
                let name = match &e {
                    Elem::Dev { name, .. } | Elem::Inst { name, .. } => name.to_string(),
                    Elem::Strap { .. } => String::new(),
                };
                self.stats.count_10t(&o, &name, &value);
            }
        }
        self.stats.size_fail = fail;
    }

    /// `cell` rules (called by [`parse_all`] after [`Library::finish`]): every
    /// instance of a master matching one is dropped (`open`), replaced by
    /// straps between its pins (`short`), or pointed at a generated subckt
    /// that makes its outputs from the user's expressions (`MASTER%cell`,
    /// complementary CMOS on the `.GLOBAL` supplies `%VDD` / `%VSS`, see
    /// `cellexpr`). Nothing happens without a rule: an undefined master is
    /// listed for the user ([`Library::undefined_masters`]). An instance whose
    /// pin count differs from the rule's pin list stays as it was, warned.
    pub fn apply_cells(&mut self, cfg: &Config) {
        use crate::cellexpr::Body;
        let owners: Vec<Option<String>> = self.order.iter().cloned().map(Some).chain(std::iter::once(None)).collect();
        // (master, kind) -> (instances, first example); and problems
        let mut done: std::collections::BTreeMap<(String, &'static str), (usize, String)> = Default::default();
        let mut bad: std::collections::BTreeMap<(String, String), (usize, String)> = Default::default();
        let mut made: Vec<(String, Subckt)> = vec![];
        for owner in &owners {
            let elems = match owner {
                Some(o) => &self.subckts[o].elems,
                None => &self.top_elems,
            };
            let hit = elems.iter().any(|e| matches!(e, Elem::Inst { master, .. } if cfg.cell_rule(master).is_some()));
            if !hit {
                continue;
            }
            let elems = match owner {
                Some(o) => std::mem::take(&mut self.subckts.get_mut(o).expect("listed subckt").elems),
                None => std::mem::take(&mut self.top_elems),
            };
            let mut out = Vec::with_capacity(elems.len());
            for mut e in elems {
                let Elem::Inst { name, nodes, master, .. } = &mut e else {
                    out.push(e);
                    continue;
                };
                let Some(rule) = cfg.cell_rule(master) else {
                    out.push(e);
                    continue;
                };
                let where_ = || format!("{}/{}", owner.as_deref().unwrap_or("(top)"), name);
                if !rule.pins.is_empty() && rule.pins.len() != nodes.len() {
                    let why = format!("the rule names {} pin(s), the line has {}", rule.pins.len(), nodes.len());
                    bad.entry((master.to_string(), why)).or_insert_with(|| (0, where_())).0 += 1;
                    out.push(e);
                    continue;
                }
                match &rule.body {
                    Body::Open => {
                        done.entry((master.to_string(), "open")).or_insert_with(|| (0, where_())).0 += 1;
                    }
                    Body::Short(idx) => {
                        let idx: Vec<usize> = if idx.is_empty() { (0..nodes.len()).collect() } else { idx.clone() };
                        if idx.iter().any(|&k| k >= nodes.len()) {
                            let why = format!("short names pin {}, the line has {}", idx.iter().max().unwrap() + 1, nodes.len());
                            bad.entry((master.to_string(), why)).or_insert_with(|| (0, where_())).0 += 1;
                            out.push(e);
                            continue;
                        }
                        done.entry((master.to_string(), "short")).or_insert_with(|| (0, where_())).0 += 1;
                        for &k in idx.iter().skip(1) {
                            out.push(Elem::Strap { a: nodes[idx[0]].clone(), b: nodes[k].clone(), rt: 0.0 });
                        }
                    }
                    Body::Logic(outs) => {
                        done.entry((master.to_string(), "expression")).or_insert_with(|| (0, where_())).0 += 1;
                        let gen = format!("{master}%cell");
                        if !self.subckts.contains_key(&gen) && !made.iter().any(|m| m.0 == gen) {
                            let elems = crate::cellexpr::build(&rule.pins, outs)
                                .into_iter()
                                .enumerate()
                                .map(|(k, (p, d, g, sr, b))| Elem::Dev {
                                    name: Name::from(format!("M{k}").as_str()),
                                    kind: DevKind::Mos,
                                    nodes: [d, g, sr, b].iter().map(|n| Name::from(n.as_str())).collect(),
                                    w: 1e-6,
                                    l: 1e-7,
                                    model: Name::from(if p { crate::cellexpr::PMOS } else { crate::cellexpr::NMOS }),
                                })
                                .collect();
                            let ports = rule.pins.iter().map(|p| Name::from(p.as_str())).collect();
                            made.push((gen.clone(), Subckt { ports, elems, ..Default::default() }));
                        }
                        *master = Name::from(gen.as_str());
                        out.push(e);
                    }
                }
            }
            match owner {
                Some(o) => self.subckts.get_mut(o).expect("listed subckt").elems = out,
                None => self.top_elems = out,
            }
        }
        if !made.is_empty() {
            for g in [crate::cellexpr::VDD, crate::cellexpr::VSS] {
                if !self.globals.iter().any(|x| x == g) {
                    self.globals.push(g.to_string());
                }
            }
            for (n, sub) in made {
                self.order.push(n.clone());
                self.subckts.insert(n, sub);
            }
        }
        if !done.is_empty() {
            let v: Vec<String> = done.iter().map(|((m, k), (n, w))| format!("{m} {k} {n} (e.g. {w})")).collect();
            self.warnings.push(format!("cells read by cell rule: {}", v.join(", ")));
        }
        for ((m, why), (n, w)) in bad {
            self.warnings.push(format!("cell rule for {m}: {n} instance(s) left as they were ({why}), e.g. {w}"));
        }
    }

    /// The top cell [`Library::flatten`] would use: the given one, else the
    /// top-level lines if any, else the last subckt no one instantiates.
    /// `None` = the top-level lines.
    pub fn top_choice(&self, top: Option<&str>) -> Result<Option<String>, String> {
        Ok(match top {
            Some(t) => {
                if !self.subckts.contains_key(t) {
                    return Err(format!("top {t} not found"));
                }
                Some(t.to_string())
            }
            None if !self.top_elems.is_empty() => None,
            None => {
                let used: std::collections::HashSet<&str> = self
                    .subckts
                    .values()
                    .flat_map(|s| s.elems.iter())
                    .filter_map(|e| if let Elem::Inst { master, .. } = e { Some(&**master) } else { None })
                    .collect();
                Some(
                    self.order
                        .iter()
                        .rev()
                        .find(|n| !used.contains(n.as_str()))
                        .ok_or("no top cell")?
                        .clone(),
                )
            }
        })
    }

    /// Instances under the top cell (see [`Library::top_choice`]) whose
    /// master is not a defined subckt and that no rule covers (`blackbox`;
    /// `res`, `cap` and `cell` were already applied). These are
    /// read as black boxes when allowed; the tools stop on them by default.
    /// Instances are counted per line in the netlist, not per flattened copy.
    pub fn undefined_masters(&self, top: Option<&str>, cfg: &Config) -> Result<Vec<Undefined>, String> {
        let top = self.top_choice(top)?;
        let mut seen: std::collections::HashSet<&str> = Default::default();
        let mut stack: Vec<(&str, &[Elem])> = vec![match &top {
            Some(t) => (t.as_str(), &self.subckts[t].elems[..]),
            None => ("(top)", &self.top_elems[..]),
        }];
        let mut m: std::collections::BTreeMap<String, Undefined> = Default::default();
        let mut models: std::collections::BTreeMap<String, Undefined> = Default::default();
        while let Some((owner, elems)) = stack.pop() {
            for e in elems {
                if let Elem::Dev { name, kind: DevKind::Mos, nodes, model, .. } = e {
                    if cfg.model_is_p(model).is_none() {
                        let x = models.entry(model.to_string()).or_insert_with(|| Undefined { master: model.to_string(), model: true, ..Default::default() });
                        x.instances += 1;
                        if x.example.is_empty() {
                            let ns: Vec<&str> = nodes.iter().map(|n| &**n).collect();
                            x.example = format!("in {owner}: {name} {} {model}", ns.join(" "));
                        }
                    }
                    continue;
                }
                let Elem::Inst { name, nodes, master, params, .. } = e else { continue };
                if let Some((k, s)) = self.subckts.get_key_value(&**master) {
                    if seen.insert(k.as_str()) {
                        stack.push((k.as_str(), &s.elems[..]));
                    }
                    continue;
                }
                if cfg.is_blackbox(master) {
                    continue;
                }
                let x = m.entry(master.to_string()).or_insert_with(|| Undefined { master: master.to_string(), ..Default::default() });
                x.instances += 1;
                if !x.pins.contains(&nodes.len()) {
                    x.pins.push(nodes.len());
                    x.pins.sort_unstable();
                }
                for (k, _) in params.as_deref().into_iter().flat_map(kv_text) {
                    if !x.params.iter().any(|q| q == k) {
                        x.params.push(k.to_string());
                    }
                }
                if x.example.is_empty() {
                    let ps: Vec<&str> = params.as_deref().into_iter().collect();
                    let ns: Vec<&str> = nodes.iter().map(|n| &**n).collect();
                    x.example = format!("in {owner}: {name} {} {master}{}{}", ns.join(" "), if ps.is_empty() { "" } else { " " }, ps.join(" "));
                }
            }
        }
        let mut v: Vec<Undefined> = m.into_values().collect();
        v.sort_by(|a, b| b.instances.cmp(&a.instances).then_with(|| a.master.cmp(&b.master)));
        let mut vm: Vec<Undefined> = models.into_values().collect();
        vm.sort_by(|a, b| b.instances.cmp(&a.instances).then_with(|| a.master.cmp(&b.master)));
        v.extend(vm);
        Ok(v)
    }

    /// A `.GLOBAL` net that is not supply-named (a global clock or enable) and
    /// is used inside a subckt without being its port becomes an extra port of
    /// that subckt and of every subckt above it, and every instance passes it
    /// on by name (called by [`parse_all`] last). The connectivity is the same
    /// as before; per-cell analysis (`--hier`) now sees the net at the cell
    /// boundary instead of a disconnected local net.
    pub fn thread_globals(&mut self, cfg: &Config) {
        let mut gs: Vec<String> = vec![];
        for g in &self.globals {
            if g != "0" && !cfg.is_supply(g) && !gs.contains(g) {
                gs.push(g.clone());
            }
        }
        if gs.is_empty() {
            return;
        }
        fn need(lib: &Library, name: &str, gs: &[String], memo: &mut HashMap<String, Vec<usize>>, depth: usize) -> Vec<usize> {
            if let Some(v) = memo.get(name) {
                return v.clone();
            }
            let Some(sub) = lib.subckts.get(name) else { return vec![] };
            let mut hit = vec![false; gs.len()];
            let mark = |hit: &mut Vec<bool>, n: &str| {
                if let Some(i) = gs.iter().position(|g| g == n) {
                    hit[i] = true;
                }
            };
            for e in &sub.elems {
                match e {
                    Elem::Dev { nodes, .. } => nodes.iter().for_each(|n| mark(&mut hit, n)),
                    Elem::Strap { a, b, .. } => {
                        mark(&mut hit, a);
                        mark(&mut hit, b);
                    }
                    Elem::Inst { nodes, master, .. } => {
                        nodes.iter().for_each(|n| mark(&mut hit, n));
                        if depth < 200 {
                            for i in need(lib, master, gs, memo, depth + 1) {
                                hit[i] = true;
                            }
                        }
                    }
                }
            }
            let v: Vec<usize> = (0..gs.len()).filter(|&i| hit[i] && !sub.ports.iter().any(|p| **p == *gs[i])).collect();
            memo.insert(name.to_string(), v.clone());
            v
        }
        let mut memo = HashMap::new();
        for n in self.order.clone() {
            need(self, &n, &gs, &mut memo, 0);
        }
        memo.retain(|_, v| !v.is_empty());
        if memo.is_empty() {
            return;
        }
        let names: Vec<Name> = gs.iter().map(|g| Name::from(g.as_str())).collect();
        for (n, v) in &memo {
            let s = self.subckts.get_mut(n).expect("listed subckt");
            s.ports.extend(v.iter().map(|&i| names[i].clone()));
        }
        let all = self.subckts.values_mut().flat_map(|s| s.elems.iter_mut()).chain(self.top_elems.iter_mut());
        for e in all {
            if let Elem::Inst { nodes, master, .. } = e {
                if let Some(v) = memo.get(&**master) {
                    nodes.extend(v.iter().map(|&i| names[i].clone()));
                }
            }
        }
        let used: Vec<&str> = (0..gs.len()).filter(|i| memo.values().any(|v| v.contains(i))).map(|i| gs[i].as_str()).collect();
        self.warnings.push(format!(
            "{} non-supply .GLOBAL net(s) ({}) used inside subckts: passed through {} subckt(s) as extra ports",
            used.len(),
            used.join(", "),
            memo.len()
        ));
    }

    /// Cells made only of `Rt` straps (metal option / EM cells), called by
    /// [`parse_all`] after [`Library::finish`]. Every closed strap is a short,
    /// except in a selector: closed straps that would join three or more of the
    /// cell's ports into one net. Straps are taken from the lowest `Rt` up
    /// (Kruskal), and a strap that would put a third port on one net is
    /// dropped as the unselected input of a selector (`IN1-OUT Rt=0.1`,
    /// `IN2-OUT Rt=1k`: only `IN1-OUT`). A strap with the same `Rt` as one
    /// already on that net cannot be ranked and is kept (warned). Chains
    /// through internal nodes (`A-M`, `M-B`) and independent straps in one cell
    /// (`A-B`, `C-D`) stay connected: keeping only the single lowest strap of
    /// the cell (the earlier rule) cut them.
    pub fn resolve_selectors(&mut self) {
        let (mut dropped, mut tied) = ((0usize, String::new()), (0usize, String::new()));
        let globals = self.globals.clone();
        for (name, sub) in self.subckts.iter_mut() {
            if sub.elems.len() < 2 || !sub.elems.iter().all(|e| matches!(e, Elem::Strap { .. })) {
                continue;
            }
            let mut order: Vec<usize> = (0..sub.elems.len())
                .filter(|&i| matches!(sub.elems[i], Elem::Strap { rt, .. } if rt < RT_OPEN))
                .collect();
            let rt = |e: &Elem| if let Elem::Strap { rt, .. } = e { *rt } else { f64::INFINITY };
            order.sort_by(|&x, &y| rt(&sub.elems[x]).total_cmp(&rt(&sub.elems[y])));
            let mut id: HashMap<String, usize> = HashMap::new();
            let mut par: Vec<usize> = vec![];
            // per root: (ports on the net, lowest Rt joined so far)
            let mut info: Vec<(usize, f64)> = vec![];
            let is_port = |n: &str| sub.ports.iter().any(|p| &**p == n) || globals.iter().any(|g| g == n) || n == "0";
            fn find(p: &mut [usize], mut x: usize) -> usize {
                while p[x] != x {
                    p[x] = p[p[x]];
                    x = p[x];
                }
                x
            }
            let mut drop_: Vec<usize> = vec![];
            for &i in &order {
                let Elem::Strap { a, b, rt } = &sub.elems[i] else { continue };
                let mut node = |n: &str, id: &mut HashMap<String, usize>| -> usize {
                    *id.entry(n.to_string()).or_insert_with(|| {
                        par.push(par.len());
                        info.push((is_port(n) as usize, f64::INFINITY));
                        par.len() - 1
                    })
                };
                let (x, y) = (node(a, &mut id), node(b, &mut id));
                let (rx, ry) = (find(&mut par, x), find(&mut par, y));
                if rx == ry {
                    continue;
                }
                let ports = info[rx].0 + info[ry].0;
                if ports >= 3 {
                    let low = info[rx].1.min(info[ry].1);
                    if (low - *rt).abs() > 1e-12 * rt.abs().max(1e-30) {
                        drop_.push(i);
                        if dropped.0 == 0 {
                            dropped.1 = name.clone();
                        }
                        dropped.0 += 1;
                        continue;
                    }
                    if tied.0 == 0 {
                        tied.1 = name.clone();
                    }
                    tied.0 += 1;
                }
                par[ry] = rx;
                info[rx] = (ports, info[rx].1.min(info[ry].1).min(*rt));
            }
            drop_.sort_unstable();
            for i in drop_.into_iter().rev() {
                sub.elems.remove(i);
            }
        }
        if dropped.0 > 0 {
            self.warnings.push(format!(
                "{} strap(s) in strap-only (EM / metal option) cells read as the unselected input of a selector (a lower-Rt strap already joins two ports there) and left open, e.g. in {}",
                dropped.0, dropped.1
            ));
        }
        if tied.0 > 0 {
            self.warnings.push(format!(
                "{} strap(s) in strap-only cells join a third port with the same Rt as the strap already there (selector or tie: cannot tell), kept closed, e.g. in {}",
                tied.0, tied.1
            ));
        }
    }

    /// Warn about nets that are a MOS bulk but match no `supply =` rule (called
    /// by [`parse_all`]). Such a net is read as a signal; if it is really a
    /// supply under another name (a ground called `GND`, a shield or dummy
    /// supply), every gate whose source sits on it loses that rail and the
    /// clock stops there with no other sign. Structural only: the bulk terminal
    /// is followed through instance ports up to the level where the net is not
    /// a port (or the top), and counted per MOS written in the netlist.
    pub fn bulk_warnings(&mut self, cfg: &Config) {
        fn visit(lib: &Library, name: &str, memo: &mut HashMap<String, Vec<bool>>, depth: usize) -> Vec<bool> {
            if let Some(v) = memo.get(name) {
                return v.clone();
            }
            let Some(sub) = lib.subckts.get(name) else { return vec![] };
            memo.insert(name.to_string(), vec![false; sub.ports.len()]);
            let mut hit: std::collections::HashSet<&str> = Default::default();
            for e in &sub.elems {
                match e {
                    Elem::Dev { kind: DevKind::Mos, nodes, .. } if nodes.len() == 4 => {
                        hit.insert(&nodes[3]);
                    }
                    Elem::Inst { nodes, master, .. } if depth < 200 => {
                        for (n, c) in nodes.iter().zip(visit(lib, master, memo, depth + 1)) {
                            if c {
                                hit.insert(n);
                            }
                        }
                    }
                    _ => {}
                }
            }
            let v: Vec<bool> = sub.ports.iter().map(|p| hit.contains(&**p)).collect();
            memo.insert(name.to_string(), v.clone());
            v
        }
        let mut memo = HashMap::new();
        for n in &self.order {
            visit(self, n, &mut memo, 0);
        }
        let mut used: std::collections::HashSet<&str> = Default::default();
        for e in self.subckts.values().flat_map(|s| s.elems.iter()).chain(self.top_elems.iter()) {
            if let Elem::Inst { master, .. } = e {
                used.insert(master);
            }
        }
        // net name -> (MOS bulks + bulk ports of children, first place)
        let mut found: std::collections::BTreeMap<String, (usize, String)> = Default::default();
        let owners = self.order.iter().map(|n| (Some(n.as_str()), &self.subckts[n])).map(|(n, s)| (n, &s.elems, Some(&s.ports)));
        let owners = owners.chain(std::iter::once((None, &self.top_elems, None)));
        for (owner, elems, ports) in owners {
            let root = owner.is_none_or(|o| !used.contains(o));
            let mut add = |n: &Name, k: usize| {
                if cfg.is_supply(n) || (!root && ports.is_some_and(|p| p.iter().any(|x| x == n))) {
                    return;
                }
                let f = found.entry(n.to_string()).or_insert_with(|| (0, owner.unwrap_or("(top)").to_string()));
                f.0 += k;
            };
            for e in elems {
                match e {
                    Elem::Dev { kind: DevKind::Mos, nodes, .. } if nodes.len() == 4 => add(&nodes[3], 1),
                    Elem::Inst { nodes, master, .. } => {
                        if let Some(v) = memo.get(&**master) {
                            for (n, &c) in nodes.iter().zip(v) {
                                if c {
                                    add(n, 1);
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        if found.is_empty() {
            return;
        }
        let mut v: Vec<(String, (usize, String))> = found.into_iter().collect();
        v.sort_by(|a, b| b.1 .0.cmp(&a.1 .0).then_with(|| a.0.cmp(&b.0)));
        let top: Vec<String> = v.iter().take(5).map(|(n, (k, o))| format!("{n} ({k} in {o})")).collect();
        let more = if v.len() > 5 { ", ..." } else { "" };
        self.warnings.push(format!(
            "{} net(s) are MOS bulk terminals but match no `supply =` rule, so they are read as signals (if one is a supply under another name, add it to `supply =`: every gate whose source sits on it loses that rail): {}{more}",
            v.len(),
            top.join(", ")
        ));
    }

    /// One warning line per kind of input the reader skipped or guessed.
    fn stats_warnings(&mut self) {
        let st = std::mem::take(&mut self.stats);
        let w = &mut self.warnings;
        if !st.ignored.is_empty() {
            let v: Vec<String> = st.ignored.iter().map(|(c, (n, e))| format!("{c} {n} (e.g. {e})")).collect();
            w.push(format!("element lines not read (no MOS/R/C/X): {}", v.join(", ")));
        }
        if !st.directives.is_empty() {
            let v: Vec<String> = st.directives.iter().map(|(d, (n, e))| format!("{d} {n} ({e})")).collect();
            w.push(format!("directives not read: {}", v.join(", ")));
        }
        if st.bad.0 > 0 {
            w.push(format!("{} malformed line(s) skipped, e.g. {}", st.bad.0, st.bad.1.join(" | ")));
        }
        if st.stray_ends.0 > 0 {
            w.push(format!(
                "{} .ENDS with no open subckt ({}): nested .SUBCKT definitions are not supported, the lines between may sit in the wrong subckt",
                st.stray_ends.0, st.stray_ends.1
            ));
        }
        if st.orphan_plus > 0 {
            w.push(format!("{} '+' continuation line(s) at the start of a file continue nothing: dropped", st.orphan_plus));
        }
        if st.open_res.0 > 0 {
            let more = if st.open_res.0 > st.open_res.1.len() { ", ..." } else { "" };
            w.push(format!("{} element(s) with a resistance of 10T or more read as open (not connected): {}{more}", st.open_res.0, st.open_res.1.join(", ")));
        }
        if st.size_fail.0 > 0 {
            w.push(format!(
                "{} parameter value(s) could not be evaluated (a resistance among them is read as a short; sizes are not used), e.g. {}",
                st.size_fail.0, st.size_fail.1
            ));
        }
    }

    /// `X` lines that are devices (called by [`parse_all`] before
    /// [`Library::finish`]). An instance whose master is not a defined subckt
    /// (in any letter case) and matches exactly one device rule becomes that
    /// device:
    /// - `nmos` / `pmos`: a MOS (`d g s b`, model = master), or a MOS capacitor
    ///   when d == s, as an `M` line would; needs exactly 4 nodes.
    /// - `res` / `cap`: a resistor / capacitor between the first two nodes; needs
    ///   2 or 3 nodes (the third, substrate / bulk, is ignored).
    ///
    /// A defined subckt of that name always wins (a PDK wrapper cell is
    /// flattened as usual). Pins given by name (`$PINS`) or another node count
    /// leave it an (unresolved) instance, with a warning.
    pub fn resolve_x_mos(&mut self, cfg: &Config) {
        if cfg.nmos.is_empty() && cfg.pmos.is_empty() && cfg.res.is_empty() && cfg.cap.is_empty() {
            return;
        }
        #[derive(Clone, Copy, PartialEq)]
        enum K {
            None,
            Mos,
            Res,
            Cap,
            Ambiguous,
        }
        let defined: crate::fx::FxHashSet<String> = self.order.iter().map(|n| n.to_lowercase()).collect();
        let mut memo: FxHashMap<Name, K> = FxHashMap::default();
        let mut kind_of = |m: &Name| {
            *memo.entry(m.clone()).or_insert_with(|| {
                if defined.contains(&m.to_lowercase()) {
                    return K::None;
                }
                let mos = cfg.nmos.iter().chain(&cfg.pmos).any(|r| r.is_match(m));
                let res = cfg.res.iter().any(|r| r.is_match(m));
                let cap = cfg.cap.iter().any(|r| r.is_match(m));
                match (mos, res, cap) {
                    (false, false, false) => K::None,
                    (true, false, false) if cfg.model_is_p(m).is_some() => K::Mos,
                    (false, true, false) => K::Res,
                    (false, false, true) => K::Cap,
                    _ => K::Ambiguous,
                }
            })
        };
        let empty: Name = Name::from("");
        let mut made: std::collections::BTreeMap<(&'static str, String), (usize, String)> = Default::default();
        let mut bad: std::collections::BTreeMap<(&'static str, String, usize), (usize, String)> = Default::default();
        let mut ambiguous: std::collections::BTreeMap<String, (usize, String)> = Default::default();
        let owners: Vec<Option<String>> = self.order.iter().cloned().map(Some).chain(std::iter::once(None)).collect();
        for owner in &owners {
            let elems = match owner {
                Some(o) => &mut self.subckts.get_mut(o).expect("listed subckt").elems,
                None => &mut self.top_elems,
            };
            for e in elems.iter_mut() {
                let Elem::Inst { name, nodes, master, wl, pins, .. } = e else { continue };
                let k = kind_of(master);
                if k == K::None {
                    continue;
                }
                let where_ = format!("{}/{}", owner.as_deref().unwrap_or("(top)"), name);
                let what = match k {
                    K::Mos => "MOS",
                    K::Res => "resistor",
                    K::Cap => "capacitor",
                    _ => {
                        ambiguous.entry(master.to_string()).or_insert((0, where_)).0 += 1;
                        continue;
                    }
                };
                let fits = pins.is_none()
                    && match k {
                        K::Mos => wl.is_some(),
                        _ => (2..=3).contains(&nodes.len()),
                    };
                if !fits {
                    bad.entry((what, master.to_string(), nodes.len())).or_insert((0, where_)).0 += 1;
                    continue;
                }
                made.entry((what, master.to_string())).or_insert((0, where_)).0 += 1;
                let mut nodes = std::mem::take(nodes);
                *e = match k {
                    K::Mos => {
                        let (w, l) = wl.expect("checked");
                        if nodes[0] == nodes[2] {
                            Elem::Dev { name: name.clone(), kind: DevKind::Cap, nodes: vec![nodes[1].clone(), nodes[0].clone()], w: 1.0, l: 1.0, model: empty.clone() }
                        } else {
                            Elem::Dev { name: name.clone(), kind: DevKind::Mos, nodes, w, l, model: master.clone() }
                        }
                    }
                    _ => {
                        nodes.truncate(2);
                        let kind = if k == K::Res { DevKind::Res } else { DevKind::Cap };
                        Elem::Dev { name: name.clone(), kind, nodes, w: 1.0, l: 1.0, model: empty.clone() }
                    }
                };
            }
        }
        for ((what, m), (n, w)) in made {
            let rule = match what {
                "MOS" => "a nmos/pmos rule",
                "resistor" => "a res rule",
                _ => "a cap rule",
            };
            self.warnings.push(format!("X instance(s) of {m} read as {what} ({m} matches {rule} and is not a subckt): {n}, e.g. {w}"));
        }
        for ((what, m, pins), (n, w)) in bad {
            let need = if what == "MOS" { "a MOS needs d g s b, by position" } else { "needs 2 or 3 nodes, by position" };
            self.warnings.push(format!("{m} matches a {what} rule but {n} X instance(s) give {pins} pins ({need}): left unresolved, e.g. {w}"));
        }
        for (m, (n, w)) in ambiguous {
            self.warnings.push(format!("{m} matches more than one of the nmos/pmos/res/cap rules: {n} X instance(s) left unresolved, e.g. {w}"));
        }
    }

    /// Checks after all files are read (called by [`parse_all`]): resolves a
    /// master that is undefined as written but defined in another letter case
    /// (CDL / SPICE names are case-insensitive for most tools), drops recursive
    /// instances (a cell containing itself), and records warnings for undefined
    /// masters and pin-count mismatches (those instances stay unresolved:
    /// connected, empty, not analyzed; see [`Flat::unresolved`]).
    pub fn finish(&mut self) {
        let mut lower: HashMap<String, Option<String>> = HashMap::new();
        for n in &self.order {
            lower.entry(n.to_lowercase()).and_modify(|v| *v = None).or_insert_with(|| Some(n.clone()));
        }
        let owners: Vec<Option<String>> = self.order.iter().cloned().map(Some).chain(std::iter::once(None)).collect();
        let mut case_fixed: std::collections::BTreeMap<(String, String), usize> = Default::default();
        let mut mismatch: std::collections::BTreeMap<(String, usize, usize), (usize, String)> = Default::default();
        let mut ifx = Interner::default();
        let mut pins_bad: std::collections::BTreeMap<String, (usize, String)> = Default::default();
        let mut empty: std::collections::BTreeMap<String, (usize, String)> = Default::default();
        for owner in &owners {
            let elems = match owner {
                Some(o) => std::mem::take(&mut self.subckts.get_mut(o).expect("listed subckt").elems),
                None => std::mem::take(&mut self.top_elems),
            };
            let mut elems = elems;
            for e in &mut elems {
                let Elem::Inst { name, nodes, master, pins, .. } = e else { continue };
                if !self.subckts.contains_key(&**master) {
                    if let Some(Some(t)) = lower.get(&master.to_lowercase()) {
                        *case_fixed.entry((master.to_string(), t.clone())).or_default() += 1;
                        *master = ifx.get(t);
                    }
                }
                let where_ = format!("{}/{}", owner.as_deref().unwrap_or("(top)"), name);
                let sub = self.subckts.get(&**master);
                if let Some(pn) = pins.take() {
                    if let Some(m) = sub {
                        // by name -> port order; an unlisted port is left open
                        let mut by: HashMap<&str, &Name> = HashMap::new();
                        for (p, n) in pn.iter().zip(nodes.iter()) {
                            by.insert(&**p, n);
                        }
                        let mut out = Vec::with_capacity(m.ports.len());
                        let mut open = 0;
                        for p in &m.ports {
                            match by.remove(&**p) {
                                Some(n) => out.push(n.clone()),
                                None => {
                                    open += 1;
                                    out.push(ifx.get(&format!("{name}:{p}:open")));
                                }
                            }
                        }
                        if open > 0 || !by.is_empty() {
                            pins_bad.entry(master.to_string()).or_insert((0, where_.clone())).0 += 1;
                        }
                        *nodes = out;
                    }
                }
                match sub {
                    None => {}
                    Some(m) if m.ports.len() != nodes.len() => {
                        let u = mismatch.entry((master.to_string(), nodes.len(), m.ports.len())).or_insert((0, where_));
                        u.0 += 1;
                    }
                    Some(m) => {
                        if m.elems.is_empty() {
                            empty.entry(master.to_string()).or_insert((0, where_)).0 += 1;
                        }
                    }
                }
            }
            match owner {
                Some(o) => self.subckts.get_mut(o).expect("listed subckt").elems = elems,
                None => self.top_elems = elems,
            }
        }
        for ((a, b), n) in case_fixed {
            self.warnings.push(format!("master {a} is not defined; using {b} (same name in another case) for {n} instance(s)"));
        }
        self.warn_net_case();
        // undefined masters are reported after the rules are applied (see
        // `Library::undefined_masters`, `undefined_report`); the tools stop on
        // them unless told to read them as black boxes
        for ((m, pins, ports), (n, w)) in mismatch {
            self.warnings.push(format!(
                "master {m} has {ports} ports but {n} instance(s) give {pins} pins: read as black boxes (pins by position, contents not used), e.g. {w}"
            ));
        }
        for (m, (n, w)) in pins_bad {
            self.warnings.push(format!("$PINS of {n} instance(s) of {m} leave a port open or name a pin {m} does not have (ignored), e.g. {w}"));
        }
        for (m, (n, w)) in empty {
            self.warnings.push(format!("subckt {m} has nothing inside: {n} instance(s) connect nothing (an empty stub, not analyzed), e.g. {w}"));
        }
        self.stats_warnings();
        // recursive instances: a back edge of a depth-first walk over masters
        let idx: HashMap<&str, usize> = self.order.iter().enumerate().map(|(i, n)| (n.as_str(), i)).collect();
        let mut color = vec![0u8; self.order.len()];
        let mut back: Vec<(usize, usize)> = vec![];
        for r in 0..self.order.len() {
            if color[r] != 0 {
                continue;
            }
            let mut st: Vec<(usize, usize)> = vec![(r, 0)];
            color[r] = 1;
            while let Some(&mut (v, ref mut ei)) = st.last_mut() {
                let elems = &self.subckts[&self.order[v]].elems;
                if *ei >= elems.len() {
                    color[v] = 2;
                    st.pop();
                    continue;
                }
                let k = *ei;
                *ei += 1;
                let Elem::Inst { master, .. } = &elems[k] else { continue };
                let Some(&c) = idx.get(&**master) else { continue };
                match color[c] {
                    0 => {
                        color[c] = 1;
                        st.push((c, 0));
                    }
                    1 => back.push((v, k)),
                    _ => {}
                }
            }
        }
        back.sort();
        for &(v, k) in back.iter().rev() {
            let owner = self.order[v].clone();
            let e = self.subckts.get_mut(&owner).expect("listed subckt").elems.remove(k);
            if let Elem::Inst { name, master, .. } = e {
                self.warnings.push(format!("instance {owner}/{name} of {master} makes the hierarchy recursive: dropped"));
            }
        }
        for n in &self.order {
            let np = self.subckts[n].ports.len();
            if np > u16::MAX as usize {
                self.warnings.push(format!("subckt {n} has {np} ports; only the first {} are followed across its boundary", u16::MAX));
            }
        }
    }

    /// R2 over the whole netlist, for per-cell analysis (`--hier`): how each
    /// supply net is used by MOS, as bits ([`RAIL_BULK_P`] .. [`RAIL_CHAN_N`]),
    /// gathered over everything the net connects to in the flat netlist
    /// (children below, parents above, `.GLOBAL` nets everywhere), so that a
    /// cell built alone reads the same rail value as a flat build. Per master
    /// (`""` = the elements outside any subckt): local net name -> bits, for
    /// supply nets only (a net with a supply name anywhere it reaches). A
    /// master used on different nets gets the union of them. Only the netlist
    /// under `top` (as [`Library::flatten`] picks it) counts.
    pub fn rail_masks(&self, cfg: &Config, top: Option<&str>) -> RailMasks {
        let Ok(top) = self.top_choice(top) else { return RailMasks::default() };
        let order = self.post_order_from(top.as_deref());
        let elems_of = |m: &str| -> Option<(&[Name], &[Elem])> {
            if m.is_empty() {
                Some((&[], &self.top_elems))
            } else {
                self.subckts.get(m).map(|s| (s.ports.as_slice(), s.elems.as_slice()))
            }
        };
        // per master: its supply names, merged by closed straps (name -> root)
        struct Local {
            root: FxHashMap<String, String>,
            mask: FxHashMap<String, u8>,
        }
        let find = |root: &FxHashMap<String, String>, n: &str| -> Option<String> {
            let mut n = root.get(n)?;
            while let Some(r) = root.get(n.as_str()) {
                if r == n {
                    break;
                }
                n = r;
            }
            Some(n.clone())
        };
        let mark = |n: &str, root: &mut FxHashMap<String, String>| -> bool {
            if root.contains_key(n) {
                return false;
            }
            root.insert(n.to_string(), n.to_string());
            true
        };
        // closed straps between a supply and another name merge them
        let straps = |elems: &[Elem], root: &mut FxHashMap<String, String>| loop {
            let mut changed = false;
            for e in elems {
                if let Elem::Strap { a, b, rt } = e {
                    if *rt >= RT_OPEN || !root.contains_key(&**a) && !root.contains_key(&**b) {
                        continue;
                    }
                    changed |= mark(a, root);
                    changed |= mark(b, root);
                    let (ra, rb) = (find(root, a).unwrap(), find(root, b).unwrap());
                    if ra != rb {
                        let (lo, hi) = if ra < rb { (ra, rb) } else { (rb, ra) };
                        root.insert(hi, lo);
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        };
        // A net is a supply when its original name is (the name where it is
        // made: the top's ports and nets, a cell's own nets, `.GLOBAL`s): a
        // cell port is a supply where every instance connects it to one.
        // Parents first: (name -> root) per master and its ports' flags.
        let mut roots: FxHashMap<&str, FxHashMap<String, String>> = FxHashMap::default();
        let mut ports_sup: FxHashMap<String, Vec<bool>> = FxHashMap::default();
        for &m in order.iter().rev() {
            let Some((ports, elems)) = elems_of(m) else { continue };
            if !m.is_empty() && cfg.is_blackbox(m) {
                continue;
            }
            let flags: Vec<bool> = if top.as_deref() == Some(m) || m.is_empty() {
                ports.iter().map(|p| cfg.is_supply(p)).collect()
            } else {
                ports_sup.get(m).cloned().unwrap_or_else(|| vec![false; ports.len()])
            };
            let is_port: crate::fx::FxHashSet<&str> = ports.iter().map(|p| &**p).collect();
            let mut root: FxHashMap<String, String> = FxHashMap::default();
            for (p, &f) in ports.iter().zip(&flags) {
                if f {
                    mark(p, &mut root);
                }
            }
            let own = |n: &str| !is_port.contains(n) && cfg.is_supply(n);
            for e in elems {
                match e {
                    Elem::Dev { nodes, .. } | Elem::Inst { nodes, .. } => {
                        for n in nodes {
                            if own(n) {
                                mark(n, &mut root);
                            }
                        }
                    }
                    Elem::Strap { a, b, .. } => {
                        for n in [a, b] {
                            if own(n) {
                                mark(n, &mut root);
                            }
                        }
                    }
                }
            }
            straps(elems, &mut root);
            for e in elems {
                let Elem::Inst { nodes, master, .. } = e else { continue };
                let Some(c) = self.subckts.get(&**master) else { continue };
                if cfg.is_blackbox(master) {
                    continue;
                }
                let here: Vec<bool> = (0..c.ports.len()).map(|k| nodes.get(k).is_some_and(|n| root.contains_key(&**n))).collect();
                match ports_sup.get_mut(&**master) {
                    Some(v) => v.iter_mut().zip(&here).for_each(|(a, b)| *a &= *b),
                    None => {
                        ports_sup.insert(master.to_string(), here);
                    }
                }
            }
            roots.insert(m, root);
        }
        let mut global: FxHashMap<String, u8> = FxHashMap::default();
        // subtree bits per master port (bottom-up)
        let mut sub: FxHashMap<&str, Vec<u8>> = FxHashMap::default();
        let mut locals: FxHashMap<&str, Local> = FxHashMap::default();
        for &m in &order {
            let Some((ports, elems)) = elems_of(m) else { continue };
            let root = roots.remove(m).unwrap_or_default();
            let mut mask: FxHashMap<String, u8> = FxHashMap::default();
            let add = |n: &str, bits: u8, mask: &mut FxHashMap<String, u8>, global: &mut FxHashMap<String, u8>| {
                if self.is_global(n) {
                    *global.entry(n.to_string()).or_default() |= bits;
                } else if let Some(r) = find(&root, n) {
                    *mask.entry(r).or_default() |= bits;
                }
            };
            for e in elems {
                match e {
                    Elem::Dev { kind: DevKind::Mos, nodes, model, .. } if nodes.len() >= 4 => {
                        let Some(p) = cfg.model_is_p(model) else { continue };
                        let (d, sr, b) = (&*nodes[0], &*nodes[2], &*nodes[3]);
                        add(b, if p { RAIL_BULK_P } else { RAIL_BULK_N }, &mut mask, &mut global);
                        // both channel ends on supplies (clamp, power switch): no vote
                        let bridge = match (find(&root, d), find(&root, sr)) {
                            (Some(x), Some(y)) => x != y,
                            _ => false,
                        };
                        if !bridge {
                            for t in [d, sr] {
                                add(t, if p { RAIL_CHAN_P } else { RAIL_CHAN_N }, &mut mask, &mut global);
                            }
                        }
                    }
                    Elem::Inst { nodes, master, .. } if !cfg.is_blackbox(master) => {
                        if let Some(v) = sub.get(&**master) {
                            for (k, &bits) in v.iter().enumerate() {
                                if let (true, Some(n)) = (bits != 0, nodes.get(k)) {
                                    add(n, bits, &mut mask, &mut global);
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            // `rail_high` / `rail_low` by original name: the nets made here
            // (a cell's port is named by its parent; the top's ports are its own)
            let is_top = m.is_empty() || top.as_deref() == Some(m);
            for n in root.keys() {
                let bits = cfg.rail_bits(n);
                if bits != 0 && (is_top || !ports.iter().any(|p| **p == **n)) {
                    add(n, bits, &mut mask, &mut global);
                }
            }
            let pm: Vec<u8> = ports.iter().map(|p| find(&root, p).and_then(|r| mask.get(&r)).copied().unwrap_or(0)).collect();
            sub.insert(m, pm);
            locals.insert(m, Local { root, mask });
        }
        // top-down: a port gets what its net carries in every parent
        let mut pushed: FxHashMap<&str, Vec<u8>> = FxHashMap::default();
        let mut nets: FxHashMap<String, FxHashMap<String, u8>> = FxHashMap::default();
        for &m in order.iter().rev() {
            let (Some((ports, elems)), Some(l)) = (elems_of(m), locals.get(m)) else { continue };
            let own = pushed.get(m).cloned().unwrap_or_default();
            let mut bits_of: FxHashMap<String, u8> = l.mask.clone();
            for (k, p) in ports.iter().enumerate() {
                if let Some(r) = find(&l.root, p) {
                    *bits_of.entry(r).or_default() |= own.get(k).copied().unwrap_or(0);
                }
            }
            let total = |n: &str| -> u8 {
                if self.is_global(n) {
                    return global.get(n).copied().unwrap_or(0);
                }
                find(&l.root, n).and_then(|r| bits_of.get(&r)).copied().unwrap_or(0)
            };
            for e in elems {
                if let Elem::Inst { nodes, master, .. } = e {
                    let Some(c) = self.subckts.get(&**master) else { continue };
                    if cfg.is_blackbox(master) {
                        continue;
                    }
                    let v = pushed.entry(master).or_insert_with(|| vec![0; c.ports.len()]);
                    for (k, n) in nodes.iter().enumerate().take(c.ports.len()) {
                        v[k] |= total(n);
                    }
                }
            }
            let table: FxHashMap<String, u8> = l.root.keys().map(|n| (n.clone(), total(n))).collect();
            nets.insert(m.to_string(), table);
        }
        RailMasks { nets, global, ports: ports_sup }
    }

    /// The masters under `top` in post order (children first), `top` last;
    /// `None`: those under the elements outside any subckt, then `""`.
    fn post_order_from(&self, top: Option<&str>) -> Vec<&str> {
        let roots: Vec<&str> = match top {
            Some(t) => self.subckts.get_key_value(t).map(|(k, _)| k.as_str()).into_iter().collect(),
            None => self.top_elems.iter().filter_map(|e| if let Elem::Inst { master, .. } = e { Some(&**master) } else { None }).collect(),
        };
        let mut order: Vec<&str> = vec![];
        let mut seen: std::collections::HashSet<&str> = Default::default();
        for root in roots {
            if !self.subckts.contains_key(root) {
                continue;
            }
            let mut st: Vec<(&str, bool)> = vec![(root, false)];
            while let Some((n, done)) = st.pop() {
                if done {
                    order.push(n);
                    continue;
                }
                if !seen.insert(n) {
                    continue;
                }
                st.push((n, true));
                for ch in self.children(n) {
                    if !seen.contains(ch) && self.subckts.contains_key(ch) {
                        st.push((ch, false));
                    }
                }
            }
        }
        if top.is_none() {
            order.push("");
        }
        order
    }

    /// For every subckt: which ports reach a device channel (MOS drain/source,
    /// resistor, closed strap) inside it, directly or through children. A port
    /// that only drives gates is `false`.
    /// Spread known rail values of subckt ports (port index -> high) through the
    /// hierarchy, both ways: a parent net whose rail value is known (its own
    /// port, or a port of some child) gives it to every child port on that net,
    /// and a child's known rail port gives it to the parent net. A gate cell
    /// alone (NAND2 with equal sizing) cannot orient its polarity classes; its
    /// instances in a parent that can tell VDD from VSS can. First value wins.
    /// Only supplies on both sides, by original name (`masks`, see
    /// [`Library::rail_masks`]; a signal port tied high is not a rail).
    pub fn spread_rails(&self, rails: &mut FxHashMap<String, Vec<(u16, bool)>>, masks: &RailMasks) {
        let empty = FxHashMap::default();
        let sup_net = |owner: Option<&str>, n: &str| masks.nets.get(owner.unwrap_or("")).unwrap_or(&empty).contains_key(n);
        let sup_port = |m: &str, k: usize| masks.ports.get(m).and_then(|v| v.get(k)).copied().unwrap_or(false);
        for _ in 0..64 {
            let mut changed = false;
            let mut owners: Vec<(Option<&str>, &Vec<Elem>)> = self.order.iter().filter_map(|n| self.subckts.get(n).map(|s| (Some(n.as_str()), &s.elems))).collect();
            owners.push((None, &self.top_elems));
            for (name, elems) in owners {
                let mut known: FxHashMap<&str, bool> = FxHashMap::default();
                if let Some(n) = name {
                    let ports = &self.subckts[n].ports;
                    for &(k, h) in rails.get(n).map(|v| v.as_slice()).unwrap_or(&[]) {
                        if let Some(p) = ports.get(k as usize) {
                            known.entry(&**p).or_insert(h);
                        }
                    }
                }
                for e in elems {
                    if let Elem::Inst { nodes, master, .. } = e {
                        for &(k, h) in rails.get(&**master).map(|v| v.as_slice()).unwrap_or(&[]) {
                            if let Some(x) = nodes.get(k as usize) {
                                known.entry(&**x).or_insert(h);
                            }
                        }
                    }
                }
                if known.is_empty() {
                    continue;
                }
                let mut adds: Vec<(String, u16, bool)> = vec![];
                for e in elems {
                    if let Elem::Inst { nodes, master, .. } = e {
                        let have = rails.get(&**master);
                        let cports = self.subckts.get(&**master).map(|c| c.ports.as_slice()).unwrap_or(&[]);
                        for (k, x) in nodes.iter().enumerate() {
                            if k >= cports.len() || !sup_net(name, x) || !sup_port(master, k) {
                                continue;
                            }
                            if let Some(&h) = known.get(&**x) {
                                if !have.is_some_and(|v| v.iter().any(|r| r.0 as usize == k)) {
                                    adds.push((master.to_string(), k as u16, h));
                                }
                            }
                        }
                    }
                }
                if let Some(n) = name {
                    for (k, p) in self.subckts[n].ports.iter().enumerate() {
                        if !sup_net(name, p) {
                            continue;
                        }
                        if let Some(&h) = known.get(&**p) {
                            if !rails.get(n).is_some_and(|v| v.iter().any(|r| r.0 as usize == k)) {
                                adds.push((n.to_string(), k as u16, h));
                            }
                        }
                    }
                }
                for (m, k, h) in adds {
                    let v = rails.entry(m).or_default();
                    if !v.iter().any(|r| r.0 == k) {
                        v.push((k, h));
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
    }

    pub fn channel_ports(&self) -> FxHashMap<String, Vec<bool>> {
        self.port_reach(false)
    }

    /// For every subckt, which ports reach a MOS gate inside its subtree (the
    /// port is read there). With [`Library::channel_ports`] this gives a port
    /// direction: gate only = input, channel = output (or pass-through).
    pub fn gate_ports(&self) -> FxHashMap<String, Vec<bool>> {
        self.port_reach(true)
    }

    fn port_reach(&self, gates: bool) -> FxHashMap<String, Vec<bool>> {
        fn visit(lib: &Library, name: &str, gates: bool, memo: &mut FxHashMap<String, Vec<bool>>, depth: usize) -> Vec<bool> {
            if let Some(v) = memo.get(name) {
                return v.clone();
            }
            let Some(sub) = lib.subckts.get(name) else { return vec![] };
            let mut hit: std::collections::HashSet<&str> = Default::default();
            for e in &sub.elems {
                match e {
                    // a MOS cap (d == s) is not a reader
                    Elem::Dev { kind: DevKind::Mos, nodes, .. } if gates => {
                        if nodes[0] != nodes[2] {
                            hit.insert(&nodes[1]);
                        }
                    }
                    Elem::Dev { kind: DevKind::Mos, nodes, .. } => {
                        hit.insert(&nodes[0]);
                        hit.insert(&nodes[2]);
                    }
                    Elem::Dev { kind: DevKind::Res, nodes, .. } if !gates => {
                        hit.insert(&nodes[0]);
                        hit.insert(&nodes[1]);
                    }
                    Elem::Strap { a, b, rt, .. } if !gates && *rt < RT_OPEN => {
                        hit.insert(a);
                        hit.insert(b);
                    }
                    Elem::Inst { nodes, master, .. } if depth < 200 => {
                        let cp = visit(lib, master, gates, memo, depth + 1);
                        for (n, c) in nodes.iter().zip(cp) {
                            if c {
                                hit.insert(n);
                            }
                        }
                    }
                    _ => {}
                }
            }
            let v: Vec<bool> = sub.ports.iter().map(|p| hit.contains(&**p)).collect();
            memo.insert(name.to_string(), v.clone());
            v
        }
        let mut memo = FxHashMap::default();
        for n in &self.order {
            visit(self, n, gates, &mut memo, 0);
        }
        memo
    }

    /// Number of ports of a subckt (0 if unknown).
    pub fn ports_of(&self, name: &str) -> usize {
        self.subckts.get(name).map_or(0, |s| s.ports.len())
    }

    /// `.GLOBAL` net: same name at every level.
    /// Node `0` (SPICE ground) is always global.
    pub fn is_global(&self, n: &str) -> bool {
        n == "0" || self.globals.iter().any(|g| g == n)
    }

    pub fn has(&self, name: &str) -> bool {
        self.subckts.contains_key(name)
    }

    /// The subckt's own definition (ports and elements, not its children's) as
    /// text, for content hashing.
    pub fn own_text(&self, name: &str) -> String {
        self.subckts.get(name).map(|s| format!("{:?}{:?}", s.ports, s.elems)).unwrap_or_default()
    }

    /// Devices written directly in the subckt (not in its children).
    pub fn own_devices(&self, name: &str) -> usize {
        self.subckts.get(name).map_or(0, |s| s.elems.iter().filter(|e| matches!(e, Elem::Dev { .. })).count())
    }

    /// Subckt names in definition order.
    pub fn names(&self) -> &[String] {
        &self.order
    }

    /// Masters of the instances directly inside `name`.
    pub fn children(&self, name: &str) -> Vec<&str> {
        let Some(sub) = self.subckts.get(name) else { return vec![] };
        sub.elems.iter().filter_map(|e| if let Elem::Inst { master, .. } = e { Some(&**master) } else { None }).collect()
    }

    /// Device count of every subckt's full subtree (MOS + R + C).
    pub fn subtree_sizes(&self) -> FxHashMap<String, u64> {
        fn visit(lib: &Library, name: &str, memo: &mut FxHashMap<String, u64>, depth: usize) -> u64 {
            if let Some(&v) = memo.get(name) {
                return v;
            }
            let Some(sub) = lib.subckts.get(name) else { return 0 };
            let mut n = 0u64;
            for e in &sub.elems {
                match e {
                    Elem::Dev { .. } => n += 1,
                    Elem::Inst { master, .. } if depth < 200 => n = n.saturating_add(visit(lib, master, memo, depth + 1)),
                    _ => {}
                }
            }
            memo.insert(name.to_string(), n);
            n
        }
        let mut memo = FxHashMap::default();
        for n in &self.order {
            visit(self, n, &mut memo, 0);
        }
        memo
    }

    /// Flatten from `top` (a subckt name), or from top-level elements, or from
    /// the last subckt that nobody instantiates.
    pub fn flatten(&self, top: Option<&str>, cfg: &Config) -> Result<Flat, String> {
        self.flatten_with(top, cfg, &|_, _, _| Open::All)
    }

    /// Like `flatten`, but an instance is expanded only when
    /// `open(path, master, port net names)` is not `Open::No` (`Open::All`
    /// expands the whole subtree without asking again); others stay closed (listed in `Flat::closed`, ports connected,
    /// contents absent). Pure-strap cells (EM) are always expanded, and so is the
    /// whole subtree of an instance whose master matches a config `open` rule.
    pub fn flatten_with(&self, top: Option<&str>, cfg: &Config, open: &dyn Fn(&str, &str, &[&str]) -> Open) -> Result<Flat, String> {
        self.flatten_level(top, cfg, open, None)
    }

    /// Like `flatten_with`; a net is a supply by its original name (where it is
    /// made), so a cell built alone takes which of its ports are supplies from
    /// its instances: `port_sup` ([`RailMasks::ports`]), or, if `None`, the
    /// ports' own names (the top of a run).
    pub fn flatten_level(&self, top: Option<&str>, cfg: &Config, open: &dyn Fn(&str, &str, &[&str]) -> Open, port_sup: Option<&[bool]>) -> Result<Flat, String> {
        let mut f = Flat::default();
        let mut names: FxHashMap<String, u32> = FxHashMap::default();
        let top_sub: Subckt;
        let mut map = FxHashMap::default();
        let top_name = self.top_choice(top)?;
        match &top_name {
            Some(t) => {
                top_sub = self.subckts.get(t).ok_or(format!("top {t} not found"))?.clone();
                for (k, p) in top_sub.ports.iter().enumerate() {
                    let id = new_net(&mut f, &mut names, p);
                    if port_sup.map_or_else(|| cfg.is_supply(p), |v| v.get(k).copied().unwrap_or(false)) {
                        f.is_supply[id as usize] = true;
                    }
                    map.insert(p.clone(), id);
                    f.top_ports.push(id);
                }
            }
            None => top_sub = Subckt { ports: vec![], elems: self.top_elems.clone(), ..Default::default() },
        }
        let mut shorts = vec![];
        let sup = std::cell::RefCell::new(Memo::default());
        self.inst(&mut f, &mut names, &top_sub, "", &map, &sup, 0, cfg, &mut shorts, open, false, 1.0)?;
        merge_shorts(&mut f, &shorts);
        Ok(f)
    }

    fn inst<'s>(
        &self,
        f: &mut Flat,
        names: &mut FxHashMap<String, u32>,
        sub: &'s Subckt,
        prefix: &str,
        map: &FxHashMap<Name, u32>,
        sup: &std::cell::RefCell<Memo>,
        depth: usize,
        cfg: &Config,
        shorts: &mut Vec<(u32, u32)>,
        open: &dyn Fn(&str, &str, &[&str]) -> Open,
        all_open: bool,
        mult: f64,
    ) -> Result<(), String> {
        if depth > 200 {
            return Err("hierarchy too deep / recursive".into());
        }
        // regex per local name once per run, not once per pin
        let is_sup = |n: &str| -> bool {
            if let Some(&b) = sup.borrow().supply.get(n) {
                return b;
            }
            let b = cfg.is_supply(n);
            sup.borrow_mut().supply.insert(n.to_string(), b);
            b
        };
        // nets local to this instance: `prefix + name` is unique to it, so they
        // need no global name lookup (one string per net, not one per pin)
        let local: std::cell::RefCell<FxHashMap<&'s str, u32>> = Default::default();


        let get = |f: &mut Flat, names: &mut FxHashMap<String, u32>, n: &'s str| -> u32 {
            if let Some(&id) = local.borrow().get(n) {
                return id;
            }
            if let Some(&id) = map.get(n) {
                return id;
            }
            let id = if self.is_global(n) {
                new_net(f, names, n)
            } else {
                let id = f.net_names.len() as u32;
                f.net_names.push(format!("{prefix}{n}"));
                f.is_supply.push(false);
                local.borrow_mut().insert(n, id);
                id
            };
            if is_sup(n) {
                f.is_supply[id as usize] = true;
            }
            id
        };
        // (EM selector cells were reduced by `Library::resolve_selectors`)
        for e in sub.elems.iter() {
            match e {
                Elem::Strap { a, b, rt } => {
                    if *rt >= RT_OPEN {
                        continue;
                    }
                    let (x, y) = (get(f, names, a), get(f, names, b));
                    shorts.push((x, y));
                }
                Elem::Dev { name, kind, nodes, w, l, model } => {
                    let pins = nodes.iter().map(|n| get(f, names, n)).collect();
                    f.devices.push(Device {
                        name: format!("{prefix}{name}"),
                        kind: *kind,
                        pins,
                        w: if *kind == DevKind::Mos { *w * mult } else { *w },
                        l: *l,
                        model: model.clone(),
                    });
                }
                Elem::Inst { name, nodes, master, m: im, .. } => {
                    let m = match self.subckts.get(&**master) {
                        Some(m) if m.ports.len() == nodes.len() => m,
                        _ => {
                            // undefined master or pin-count mismatch (warned once by
                            // `Library::finish`): ports connected by position and read
                            // as a black box (contents unknown, not empty): a clock
                            // into it makes its undriven outputs `BBOX_<net>` roots
                            // (low-confidence candidates), never a silent stop
                            let ports: Vec<(Name, u32)> =
                                nodes.iter().enumerate().map(|(k, n)| (Name::from(k.to_string()), get(f, names, n))).collect();
                            let path = format!("{prefix}{name}");
                            f.instances.push(Instance { path: path.clone(), master: master.to_string(), ports });
                            let hub = new_net(f, names, &format!("{path}/__blackbox__"));
                            f.blackboxes.push((hub, f.instances.len() - 1));
                            if !cfg.is_blackbox(master) {
                                f.unresolved.push(f.instances.len() - 1);
                            }
                            continue;
                        }
                    };
                    // per master once: rule answers
                    let known = sup.borrow().master.get(&**master).cloned();
                    let (std_type, blackbox, open_rule) = known.unwrap_or_else(|| {
                        let v = (cfg.std_cell_type(master).map(str::to_string), cfg.is_blackbox(master), cfg.is_open(master));
                        sup.borrow_mut().master.insert(master.to_string(), v.clone());
                        v
                    });
                    // a port's own name does not make the net a supply (the
                    // net's original name, outside, decides)
                    let ids: Vec<u32> = nodes.iter().map(|n| get(f, names, n)).collect();
                    let path = format!("{prefix}{name}");
                    f.instances.push(Instance {
                        path: path.clone(),
                        master: master.to_string(),
                        ports: m.ports.iter().cloned().zip(ids.iter().copied()).collect(),
                    });
                    if let Some(t) = std_type {
                        f.std_cells.push((path.clone(), master.to_string(), t));
                    }
                    if blackbox {
                        let hub = new_net(f, names, &format!("{path}/__blackbox__"));
                        f.blackboxes.push((hub, f.instances.len() - 1));
                        continue;
                    }
                    let straps = m.elems.iter().all(|e| matches!(e, Elem::Strap { .. }));
                    let mut forced = all_open || open_rule;
                    if !straps && !forced {
                        let pn: Vec<&str> = ids.iter().map(|&id| f.net_names[id as usize].as_str()).collect();
                        match open(&path, master, &pn) {
                            Open::No => {
                                f.closed.push(f.instances.len() - 1);
                                continue;
                            }
                            Open::Yes => {}
                            Open::All => forced = true,
                        }
                    }
                    let sub_map: FxHashMap<Name, u32> = m.ports.iter().cloned().zip(ids).collect();
                    self.inst(f, names, m, &format!("{path}/"), &sub_map, sup, depth + 1, cfg, shorts, open, forced, mult * im)?;
                }
            }
        }
        Ok(())
    }
}

/// Config regex answers per name, computed once per flatten.
#[derive(Default)]
struct Memo {
    supply: FxHashMap<String, bool>,
    /// master -> (std cell type, black box, `open` rule)
    master: FxHashMap<String, (Option<String>, bool, bool)>,
}

/// Merge nets joined by closed straps and renumber densely.
fn merge_shorts(f: &mut Flat, shorts: &[(u32, u32)]) {
    if shorts.is_empty() {
        return;
    }
    let n = f.net_names.len();
    let mut p: Vec<u32> = (0..n as u32).collect();
    fn find(p: &mut [u32], mut x: u32) -> u32 {
        while p[x as usize] != x {
            p[x as usize] = p[p[x as usize] as usize];
            x = p[x as usize];
        }
        x
    }
    for &(a, b) in shorts {
        let (ra, rb) = (find(&mut p, a), find(&mut p, b));
        if ra != rb {
            // lowest id survives: it is the highest-level spelling
            let (lo, hi) = if ra < rb { (ra, rb) } else { (rb, ra) };
            p[hi as usize] = lo;
        }
    }
    let mut new_id = vec![u32::MAX; n];
    let mut names = vec![];
    let mut sup = vec![];
    for i in 0..n {
        if find(&mut p, i as u32) == i as u32 {
            new_id[i] = names.len() as u32;
            names.push(std::mem::take(&mut f.net_names[i]));
            sup.push(false);
        }
    }
    let mut map = vec![0u32; n];
    for i in 0..n {
        let r = find(&mut p, i as u32) as usize;
        map[i] = new_id[r];
        sup[new_id[r] as usize] |= f.is_supply[i];
        if r != i {
            f.aliases.insert(std::mem::take(&mut f.net_names[i]), new_id[r]);
        }
    }
    let m = |x: &mut u32| *x = map[*x as usize];
    for d in &mut f.devices {
        d.pins.iter_mut().for_each(m);
    }
    f.top_ports.iter_mut().for_each(m);
    for inst in &mut f.instances {
        inst.ports.iter_mut().for_each(|(_, x)| m(x));
    }
    for (hub, _) in &mut f.blackboxes {
        m(hub);
    }
    f.net_names = names;
    f.is_supply = sup;
}

fn new_net(f: &mut Flat, names: &mut FxHashMap<String, u32>, full: &str) -> u32 {
    if let Some(&id) = names.get(full) {
        return id;
    }
    let id = f.net_names.len() as u32;
    f.net_names.push(full.to_string());
    f.is_supply.push(false);
    names.insert(full.to_string(), id);
    id
}

pub fn load(texts: &[String], top: Option<&str>, cfg: &Config) -> Result<Flat, String> {
    parse_all(texts, cfg)?.flatten(top, cfg)
}

/// Read netlist files for [`parse_all`]: bytes that are not UTF-8 (a comment in
/// EUC-KR / Latin-1) are replaced instead of failing the run, and `.INCLUDE` /
/// `.INC` lines (path quoted or bare, relative to the including file) pull in
/// the named file once, before the rest of the including file. `$VAR`,
/// `${VAR}` and a leading `~` in an include path are expanded from the
/// environment. Returns the texts and warnings (an include that cannot be read
/// or names an unset variable).
pub fn read_netlists(paths: &[String]) -> Result<(Vec<String>, Vec<String>), String> {
    fn read(
        p: &std::path::Path,
        top: bool,
        seen: &mut std::collections::HashSet<std::path::PathBuf>,
        out: &mut Vec<String>,
        warn: &mut Vec<String>,
    ) -> Result<(), String> {
        let key = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        if !seen.insert(key) {
            return Ok(());
        }
        let bytes = match std::fs::read(p) {
            Ok(b) => b,
            Err(e) if top => return Err(format!("{}: {e}", p.display())),
            Err(e) => {
                warn.push(format!(".INCLUDE {}: {e} (skipped)", p.display()));
                return Ok(());
            }
        };
        let mut text = match String::from_utf8(bytes) {
            Ok(t) => t,
            Err(e) => {
                warn.push(format!("{}: not UTF-8; invalid bytes replaced (comments in another encoding are harmless)", p.display()));
                String::from_utf8_lossy(e.as_bytes()).into_owned()
            }
        };
        if text.starts_with('\u{feff}') {
            text.drain(..'\u{feff}'.len_utf8());
        }
        let dir = p.parent().map(|d| d.to_path_buf()).unwrap_or_default();
        for line in text.lines() {
            let t = line.trim_start();
            if !t.starts_with('.') {
                continue;
            }
            let mut it = t.splitn(2, char::is_whitespace);
            let head = it.next().unwrap_or("").to_ascii_lowercase();
            if head != ".include" && head != ".inc" {
                continue;
            }
            let arg = code_part(it.next().unwrap_or("")).trim();
            let arg = arg.trim_matches(|c| c == '\'' || c == '"');
            if arg.is_empty() {
                warn.push(format!("{}: {} without a file name (skipped)", p.display(), t.trim()));
                continue;
            }
            let arg = match expand_env(arg) {
                Ok(a) => a,
                Err(v) => {
                    warn.push(format!("{}: {} uses ${v}, which is not set (skipped)", p.display(), t.trim()));
                    continue;
                }
            };
            let q = std::path::Path::new(&arg);
            let q = if q.is_absolute() { q.to_path_buf() } else { dir.join(q) };
            read(&q, false, seen, out, warn)?;
        }
        out.push(text);
        Ok(())
    }
    let mut seen = Default::default();
    let (mut out, mut warn) = (vec![], vec![]);
    for p in paths {
        read(std::path::Path::new(p), true, &mut seen, &mut out, &mut warn)?;
    }
    Ok((out, warn))
}

/// `$VAR` / `${VAR}` and a leading `~` from the environment; `Err(name)` for an
/// unset variable.
fn expand_env(s: &str) -> Result<String, String> {
    let mut out = String::new();
    let s = match s.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            out.push_str(&std::env::var("HOME").map_err(|_| "HOME".to_string())?);
            rest
        }
        _ => s,
    };
    let mut it = s.char_indices().peekable();
    while let Some((_, c)) = it.next() {
        if c != '$' {
            out.push(c);
            continue;
        }
        let braced = it.peek().is_some_and(|&(_, c)| c == '{');
        if braced {
            it.next();
        }
        let mut name = String::new();
        while let Some(&(_, c)) = it.peek() {
            if c.is_ascii_alphanumeric() || c == '_' {
                name.push(c);
                it.next();
            } else {
                break;
            }
        }
        if braced && it.next().map(|x| x.1) != Some('}') {
            return Err(name);
        }
        if name.is_empty() {
            out.push('$');
            continue;
        }
        out.push_str(&std::env::var(&name).map_err(|_| name.clone())?);
    }
    Ok(out)
}

/// Print netlist warnings on stderr: at most `max` lines, then a count.
pub fn print_warnings(w: &[String], max: usize) {
    for x in w.iter().take(max) {
        eprintln!("[netlist] warning: {x}");
    }
    if w.len() > max {
        eprintln!("[netlist] ... {} more warnings", w.len() - max);
    }
}

/// Parse all netlist texts into one library. `cfg` is used only for the
/// `nmos` / `pmos` model rules: an `X` line whose master is not a defined
/// subckt but matches one of them is read as a MOS ([`Library::resolve_x_mos`]).
/// One undefined master (see [`Library::undefined_masters`]).
#[derive(Debug, Clone, Default)]
pub struct Undefined {
    /// The master name, or for `model` the MOS model name.
    pub master: String,
    /// A MOS model that neither `nmos` nor `pmos` matches (R1: P / N come
    /// from the model rules only); `instances` counts its device lines.
    pub model: bool,
    /// instance lines under the top cell
    pub instances: usize,
    /// pin counts seen (sorted)
    pub pins: Vec<usize>,
    /// parameter names seen on the lines (lower case, `M` left out)
    pub params: Vec<String>,
    /// the first instance, rebuilt: `in OWNER: NAME nodes.. MASTER k=v..`
    pub example: String,
}

/// What the command-line tools do after parsing: `Err(report)` when masters
/// without a definition or rule remain under the top cell and `allow` is off
/// (stop before the analysis); with `allow`, the one-line warning to print.
pub fn gate_undefined(lib: &Library, top: Option<&str>, cfg: &Config, allow: bool) -> Result<Option<String>, String> {
    let u = lib.undefined_masters(top, cfg)?;
    if u.is_empty() {
        return Ok(None);
    }
    if !allow {
        return Err(format!("stopped before the analysis.\n{}", undefined_report(&u)));
    }
    Ok(Some(undefined_warning(&u)))
}

/// The one-line warning when undefined masters are read as black boxes
/// (`--allow-undefined`): most instances first, the first five by name.
pub fn undefined_warning(u: &[Undefined]) -> String {
    let u: Vec<&Undefined> = u.iter().collect();
    undefined_warning_rest(&u)
}

fn undefined_warning_rest(u: &[&Undefined]) -> String {
    let (um, u): (Vec<&Undefined>, Vec<&Undefined>) = u.iter().copied().partition(|x| x.model);
    let mw = if um.is_empty() {
        String::new()
    } else {
        let ex: Vec<String> = um.iter().take(5).map(|x| format!("{} ({})", x.master, x.instances)).collect();
        format!("{} MOS model(s) match neither nmos nor pmos, read as unknown (neither on nor off): {}{}", um.len(), ex.join(", "), if um.len() > 5 { ", ..." } else { "" })
    };
    if u.is_empty() {
        return mw;
    }
    let mw = if mw.is_empty() { mw } else { format!("; {mw}") };
    let total: usize = u.iter().map(|x| x.instances).sum();
    let top: Vec<String> = u.iter().take(5).map(|x| format!("{} ({})", x.master, x.instances)).collect();
    let more = if u.len() > 5 { ", ..." } else { "" };
    format!(
        "{} undefined master(s), {total} instance line(s) read as black boxes (contents unknown: a clock into one makes its undriven outputs BBOX_<net> roots, latches behind get review blackbox_clock): {}{more}{mw}",
        u.len(),
        top.join(", ")
    )
}

/// The report the tools print when undefined masters remain: what each one
/// looks like, then a rules-file stub with one commented line per choice, to
/// copy into `--config` and uncomment.
pub fn undefined_report(u: &[Undefined]) -> String {
    let u: Vec<&Undefined> = u.iter().collect();
    undefined_report_rest(&u)
}

fn undefined_report_rest(u: &[&Undefined]) -> String {
    use std::fmt::Write;
    let (um, u): (Vec<&Undefined>, Vec<&Undefined>) = u.iter().copied().partition(|x| x.model);
    let total: usize = u.iter().map(|x| x.instances).sum();
    let mut s = String::new();
    if !um.is_empty() {
        let _ = writeln!(s, "{} MOS model(s) that neither the `nmos` nor the `pmos` rule matches (P / N come only from these rules):", um.len());
        for x in &um {
            let _ = writeln!(s, "  {:<24} {:>6} device line(s)  {}", x.master, x.instances, x.example);
        }
        let _ = writeln!(s);
        let _ = writeln!(s, "Add each model to a rule in the --config file (regexes matching the whole name), e.g.:");
        for x in &um {
            let re = regex::escape(&x.master);
            let _ = writeln!(s, "# nmos = {re}");
            let _ = writeln!(s, "# pmos = {re}");
        }
        let _ = writeln!(s);
        if u.is_empty() {
            let _ = write!(s, "Or pass --allow-undefined to read those devices as unknown (neither on nor off).");
            return s;
        }
    }
    let _ = writeln!(s, "{} master(s) used without a .SUBCKT definition and without a rule ({} instance line(s)):", u.len(), total);
    for x in &u {
        let pins: Vec<String> = x.pins.iter().map(|p| p.to_string()).collect();
        let _ = writeln!(
            s,
            "  {:<24} {:>6} inst  pins {:<5} params {:<16} {}",
            x.master,
            x.instances,
            pins.join("/"),
            if x.params.is_empty() { "-".to_string() } else { x.params.join(",") },
            x.example
        );
    }
    let _ = writeln!(s);
    let _ = writeln!(s, "Tell the tool what each one is: add the netlist that defines it, or a `cell` line to the --config file:");
    let _ = writeln!(s, "a boolean expression per output (name the pins in line order, then OUT = expression with");
    let _ = writeln!(s, "! not, & and, | or, ^ xor, 0, 1, parentheses; pins not used are not connected), open, or short.");
    let _ = writeln!(s, "Fill in one line per cell and uncomment it (the name is a regex matching the whole master name):");
    let _ = writeln!(s);
    for x in &u {
        let re = regex::escape(&x.master);
        let n = x.pins.iter().copied().max().unwrap_or(0);
        let _ = writeln!(s, "# {}  ({} inst, {} pin(s){}), e.g. {}", x.master, x.instances, n, if x.params.is_empty() { String::new() } else { format!(", params {}", x.params.join(",")) }, x.example);
        let names: Vec<String> = (1..=n).map(|k| format!("P{k}")).collect();
        let _ = writeln!(s, "# cell {re} = ({}) OUT = ...", names.join(" "));
        let _ = writeln!(s, "# cell {re} = open");
        let _ = writeln!(s, "# cell {re} = short");
    }
    let _ = writeln!(s);
    let _ = write!(s, "Or pass --allow-undefined to read them all as black boxes (latches behind them get review blackbox_clock){}.", if um.is_empty() { "" } else { " and the MOS of unmatched models as unknown" });
    s
}

pub fn parse_all(texts: &[String], cfg: &Config) -> Result<Library, String> {
    let mut lib = Library::default();
    for t in texts {
        lib.parse(t)?;
    }
    lib.eval_sizes();
    lib.resolve_x_mos(cfg);
    lib.finish();
    lib.resolve_selectors();
    lib.apply_cells(cfg);
    lib.thread_globals(cfg);
    lib.bulk_warnings(cfg);
    Ok(lib)
}

/// Target chunk size for parallel parsing.
pub const PARSE_CHUNK: usize = 1 << 20;

/// Cut `text` into pieces of at least `target` bytes. A piece starts only at a
/// line whose first non-blank character is a letter or `.` (an element or a
/// control line), so a `+` continuation always stays with the line it extends.
fn split_chunks(text: &str, target: usize) -> Vec<&str> {
    let b = text.as_bytes();
    let mut out = vec![];
    let mut start = 0;
    let mut pos = target;
    while pos < b.len() {
        let Some(nl) = b[pos..].iter().position(|&c| c == b'\n').map(|o| o + pos) else { break };
        let line = nl + 1;
        let first = b[line..].iter().find(|c| **c != b' ' && **c != b'\t');
        if first.is_some_and(|c| c.is_ascii_alphabetic() || *c == b'.') {
            out.push(&text[start..line]);
            start = line;
            pos = line.saturating_add(target);
        } else {
            pos = line;
        }
    }
    out.push(&text[start..]);
    out
}

/// Shared, immutable name (netlist token). Every token is stored once per parse
/// chunk: a bus bit like `IN<5>` used by thousands of instance lines costs one
/// allocation, and each use 16 bytes.
pub type Name = std::sync::Arc<str>;

#[derive(Default)]
struct Interner(crate::fx::FxHashSet<Name>);

impl Interner {
    fn get(&mut self, s: &str) -> Name {
        if let Some(n) = self.0.get(s) {
            return n.clone();
        }
        let n: Name = s.into();
        self.0.insert(n.clone());
        n
    }
}

/// One logical netlist line, classified.
enum Line {
    Skip,
    Subckt(String, Vec<Name>, Vec<(String, String)>),
    Ends,
    Global(Vec<String>),
    Param(Vec<(String, String)>),
    /// element, sizes to evaluate later, flags ([`NO_W`], [`NFIN_W`])
    Elem(Elem, Option<Box<SizeExpr>>, u8),
    /// element letter not read, element name
    Ignored(char, String),
    /// dot directive not read (lower case), the line (cut)
    Directive(String, String),
    /// malformed line (skipped)
    Bad(String),
    /// element of [`RT_OPEN`] or more: name, value as written, the element
    /// (always open: a strap is kept with its Rt, which no step closes;
    /// anything else is dropped)
    Big(String, String, Elem),
}

const NO_W: u8 = 1;
const NFIN_W: u8 = 2;

/// The code part of one physical line: `""` for a `*` comment line, else the
/// text before the first `$` comment. A `$` starts a comment at the line start
/// or after white space or `,`, outside quotes; a `$` inside a token
/// (`net$1`) is part of it. The `$PINS` keyword is not a comment.
pub fn code_part(raw: &str) -> &str {
    let t = raw.trim_start();
    if t.starts_with('*') {
        return "";
    }
    let b = raw.as_bytes();
    let mut q: Option<u8> = None;
    for (i, &c) in b.iter().enumerate() {
        if let Some(e) = q {
            if c == e {
                q = None;
            }
            continue;
        }
        match c {
            b'\'' | b'"' => q = Some(c),
            b'{' => q = Some(b'}'),
            b'$' if i == 0 || b[i - 1].is_ascii_whitespace() || b[i - 1] == b',' => {
                let r = &b[i + 1..];
                let pins = r.len() >= 4 && r[..4].eq_ignore_ascii_case(b"pins") && r.get(4).is_none_or(|c| c.is_ascii_whitespace());
                if !pins {
                    return &raw[..i];
                }
            }
            _ => {}
        }
    }
    raw
}

/// Join `k = v` into `k=v` and drop white space inside quotes / braces, so that
/// every parameter is one token. Most lines need nothing (returned as is).
pub fn normalize(line: String) -> String {
    let b = line.as_bytes();
    let needs = b.iter().any(|&c| c == b'\'' || c == b'"' || c == b'{')
        || b.windows(2).any(|w| (w[0].is_ascii_whitespace() && w[1] == b'=') || (w[0] == b'=' && w[1].is_ascii_whitespace()));
    if !needs {
        return line;
    }
    let mut out = String::with_capacity(line.len());
    let mut q: Option<char> = None;
    let mut after_eq = false;
    for c in line.chars() {
        if let Some(e) = q {
            if c == e {
                q = None;
            }
            if !c.is_whitespace() {
                out.push(c);
            }
            continue;
        }
        match c {
            '\'' | '"' => {
                q = Some(c);
                out.push(c);
                after_eq = false;
            }
            '{' => {
                q = Some('}');
                out.push(c);
                after_eq = false;
            }
            '=' => {
                while out.ends_with(|x: char| x.is_whitespace()) {
                    out.pop();
                }
                out.push('=');
                after_eq = true;
            }
            c if c.is_whitespace() => {
                if !after_eq {
                    out.push(c);
                }
            }
            c => {
                out.push(c);
                after_eq = false;
            }
        }
    }
    out
}

/// Comment-stripped lines with `+` continuations joined (comment and blank lines
/// between a line and its continuation are skipped), and the number of `+`
/// lines that continue nothing (dropped).
fn logical_lines(text: &str) -> (Vec<String>, usize) {
    let mut lines: Vec<String> = Vec::new();
    let mut orphans = 0;
    for raw in text.lines() {
        let ts = code_part(raw).trim();
        if ts.is_empty() {
            continue;
        }
        if let Some(rest) = ts.strip_prefix('+') {
            match lines.last_mut() {
                Some(last) => {
                    last.push(' ');
                    last.push_str(rest);
                }
                None => orphans += 1,
            }
            continue;
        }
        lines.push(ts.to_string());
    }
    (lines.into_iter().map(normalize).collect(), orphans)
}

/// A resistance-like parameter name: `R`, `Rt`, `res`, `resistance` (any case).
fn is_res_key(k: &str) -> bool {
    ["r", "rt", "res", "resistance"].iter().any(|x| k.eq_ignore_ascii_case(x))
}

/// `k=v` tokens as (lower-case key, value).
/// `k=v k=v` (an instance's [`Elem::Inst`] `params`) as pairs.
fn kv_text(s: &str) -> impl Iterator<Item = (&str, &str)> {
    s.split(' ').filter_map(|t| t.split_once('='))
}

fn kv_pairs<'a>(toks: impl Iterator<Item = &'a &'a str>) -> Vec<(String, String)> {
    toks.filter_map(|t| t.split_once('=')).filter(|(k, _)| !k.is_empty()).map(|(k, v)| (k.to_ascii_lowercase(), v.to_string())).collect()
}

/// Sizes of a device line from its `k=v` tokens: `(w * m, l)` when all are
/// plain numbers, else the texts to evaluate later; and flags.
fn sizes(toks: &[&str], mos: bool) -> ((f64, f64), Option<Box<SizeExpr>>, u8) {
    let mut x = SizeExpr::default();
    for t in toks {
        if let Some((k, v)) = t.split_once('=') {
            let slot = match k.to_ascii_lowercase().as_str() {
                "w" => &mut x.w,
                "l" => &mut x.l,
                "m" => &mut x.m,
                "nfin" => &mut x.nfin,
                "nf" => &mut x.nf,
                _ => continue,
            };
            *slot = Some(v.to_string());
        }
    }
    let num = |v: &Option<String>| -> Result<Option<f64>, ()> {
        match v {
            None => Ok(None),
            Some(t) => parse_eng(t).map(Some).ok_or(()),
        }
    };
    let flags = if !mos || x.w.is_some() {
        0
    } else if x.nfin.is_some() {
        NFIN_W
    } else {
        NO_W
    };
    match (num(&x.w), num(&x.l), num(&x.m), num(&x.nfin), num(&x.nf)) {
        (Ok(w), Ok(l), Ok(m), Ok(nfin), Ok(nf)) => (size_of(w, l, m, nfin, nf), None, flags),
        _ => ((1.0, 1.0), Some(Box::new(x)), flags),
    }
}

/// `(w * m, l)`; a missing `W` is `nfin * nf` (fins) or 1.
fn size_of(w: Option<f64>, l: Option<f64>, m: Option<f64>, nfin: Option<f64>, nf: Option<f64>) -> (f64, f64) {
    let m = m.filter(|&m| m > 0.0).unwrap_or(1.0);
    let w = w.or_else(|| nfin.map(|n| n * nf.filter(|&f| f > 0.0).unwrap_or(1.0))).unwrap_or(1.0);
    (w * m, l.unwrap_or(1.0))
}

fn parse_line(line: &str, it: &mut Interner) -> Line {
    let toks: Vec<&str> = line.split_whitespace().collect();
    if toks.is_empty() {
        return Line::Skip;
    }
    let cut = |s: &str| s.chars().take(120).collect::<String>();
    let head = toks[0].to_ascii_lowercase();
    if head == ".subckt" {
        let Some(name) = toks.get(1) else { return Line::Bad("SUBCKT without name".into()) };
        // `PARAM:` / `PARAMS:` (HSPICE, some CDL writers) ends the port list
        let ports = toks[2..]
            .iter()
            .take_while(|t| !t.ends_with(':'))
            .filter(|t| !t.contains('='))
            .flat_map(|s| expand_bus(s))
            .map(|p| it.get(&p))
            .collect();
        return Line::Subckt(name.to_string(), ports, kv_pairs(toks[2..].iter()));
    }
    if head == ".ends" {
        return Line::Ends;
    }
    if head == ".global" {
        return Line::Global(toks[1..].iter().map(|s| s.to_string()).collect());
    }
    if head == ".param" || head == ".params" {
        return Line::Param(kv_pairs(toks[1..].iter()));
    }
    if head.starts_with('.') {
        // read elsewhere (`.INCLUDE`: `read_netlists`) or no effect on structure
        return match head.as_str() {
            ".include" | ".inc" | ".end" | ".option" | ".options" | ".model" | ".temp" => Line::Skip,
            _ => Line::Directive(head, cut(line)),
        };
    }
    let first = head.chars().next().unwrap();
    let elem = match first {
        'm' if toks.len() < 5 => return Line::Bad(format!("MOS line with fewer than 4 nodes: {}", cut(line))),
        'm' if toks[1] == toks[3] => {
            // MOS capacitor (d == s): gate-to-channel capacitance only
            (Elem::Dev { name: it.get(toks[0]), kind: DevKind::Cap, nodes: vec![it.get(toks[2]), it.get(toks[1])], w: 1.0, l: 1.0, model: it.get("") }, None, 0)
        }
        'm' => {
            let ((w, l), x, flags) = sizes(&toks[5..], true);
            let e = Elem::Dev {
                name: it.get(toks[0]),
                kind: DevKind::Mos,
                nodes: toks[1..5].iter().map(|s| it.get(s)).collect(),
                w,
                l,
                model: it.get(toks.get(5).filter(|t| !t.contains('=')).copied().unwrap_or("")),
            };
            (e, x, flags)
        }
        'r' if toks.len() >= 3 => {
            // value: `R=` / `value=`, else the first plain number after the nodes
            let v = toks[3..]
                .iter()
                .filter_map(|t| t.split_once('='))
                .find(|(k, _)| is_res_key(k) || k.eq_ignore_ascii_case("value"))
                .map(|(_, v)| v)
                .or_else(|| toks[3..].iter().copied().find(|t| !t.contains('=') && (parse_eng(t).is_some() || t.starts_with(['\'', '{']))));
            let x = match v.map(|v| (v, parse_eng(v))) {
                Some((_, Some(r))) if r >= RT_OPEN => None,
                Some((v, None)) => Some(Box::new(SizeExpr { r: Some(v.to_string()), ..Default::default() })),
                _ => None,
            };
            let e = Elem::Dev { name: it.get(toks[0]), kind: DevKind::Res, nodes: toks[1..3].iter().map(|s| it.get(s)).collect(), w: 1.0, l: 1.0, model: it.get("") };
            if let Some((v, Some(r))) = v.map(|v| (v, parse_eng(v))) {
                if r >= RT_OPEN {
                    return Line::Big(toks[0].to_string(), v.to_string(), e);
                }
            }
            (e, x, 0)
        }
        'c' if toks.len() >= 3 => (
            Elem::Dev {
                name: it.get(toks[0]),
                kind: if first == 'r' { DevKind::Res } else { DevKind::Cap },
                nodes: toks[1..3].iter().map(|s| it.get(s)).collect(),
                w: 1.0,
                l: 1.0,
                model: it.get(""),
            },
            None,
            0,
        ),
        'r' | 'c' => return Line::Bad(format!("{} line with fewer than 2 nodes: {}", first.to_ascii_uppercase(), cut(line))),
        'x' => {
            // `$PINS pin=net ...`: pins by name; the positional part still names the master
            let (main, by_name) = match toks.iter().position(|t| t.eq_ignore_ascii_case("$pins")) {
                Some(p) => (&toks[..p], Some(&toks[p + 1..])),
                None => (&toks[..], None),
            };
            let plain = main[1..].iter().filter(|t| !t.contains('=')).count();
            // `X a b [master] Rt=..` is a strap; with more pins an instance
            // (opened below when Rt is 10T or more)
            if by_name.is_none() && plain <= 3 && main[1..].iter().any(|t| t.split_once('=').is_some_and(|(k, _)| k.eq_ignore_ascii_case("rt"))) {
                let nodes: Vec<&str> = main[1..].iter().copied().filter(|t| !t.contains('=')).collect();
                if nodes.len() < 2 {
                    return Line::Bad(format!("bad Rt resistor line: {}", cut(line)));
                }
                let raw = main[1..].iter().find_map(|t| t.split_once('=').filter(|(k, _)| k.eq_ignore_ascii_case("rt")).map(|(_, v)| v)).unwrap_or("");
                match parse_eng(raw) {
                    Some(rt) if rt >= RT_OPEN => return Line::Big(toks[0].to_string(), raw.to_string(), Elem::Strap { a: it.get(nodes[0]), b: it.get(nodes[1]), rt }),
                    Some(rt) => (Elem::Strap { a: it.get(nodes[0]), b: it.get(nodes[1]), rt }, None, 0),
                    // an expression: a resistor, opened if it evaluates to 10T or more
                    None => (
                        Elem::Dev { name: it.get(toks[0]), kind: DevKind::Res, nodes: vec![it.get(nodes[0]), it.get(nodes[1])], w: 1.0, l: 1.0, model: it.get("") },
                        Some(Box::new(SizeExpr { r: Some(raw.to_string()), ..Default::default() })),
                        0,
                    ),
                }
            } else {
                let body: Vec<&str> = main[1..].iter().copied().filter(|t| !t.contains('=')).collect();
                let split = if let Some(p) = body.iter().position(|t| *t == "/") {
                    body.get(p + 1).map(|m| (body[..p].to_vec(), m.to_string()))
                } else if let Some(p) = body.iter().position(|t| t.len() > 1 && t.starts_with('/')) {
                    // `/MASTER` written without a space
                    Some((body[..p].to_vec(), body[p][1..].to_string()))
                } else {
                    body.split_last().map(|(m, n)| (n.to_vec(), m.to_string()))
                };
                let Some((nodes, master)) = split else { return Line::Bad(format!("X without master: {}", cut(line))) };
                let params: Vec<&str> = main[1..].iter().copied().filter(|t| t.contains('=')).collect();
                let other: Vec<String> = params
                    .iter()
                    .filter_map(|t| t.split_once('='))
                    .filter(|(k, _)| !k.is_empty() && !k.eq_ignore_ascii_case("m"))
                    .map(|(k, v)| format!("{}={v}", k.to_ascii_lowercase()))
                    .collect();
                let other_params = (!other.is_empty()).then(|| it.get(&other.join(" ")));
                let (nodes, pins): (Vec<Name>, Option<Box<[Name]>>) = match by_name {
                    None => (nodes.iter().flat_map(|s| expand_bus(s)).map(|n| it.get(&n)).collect(), None),
                    Some(pairs) => {
                        let mut ns = vec![];
                        let mut ps = vec![];
                        for t in pairs {
                            let Some((p, n)) = t.split_once('=') else { continue };
                            let (pb, nb) = (expand_bus(p), expand_bus(n));
                            if pb.len() == nb.len() {
                                for (p, n) in pb.iter().zip(&nb) {
                                    ps.push(it.get(p));
                                    ns.push(it.get(n));
                                }
                            } else {
                                ps.push(it.get(p));
                                ns.push(it.get(n));
                            }
                        }
                        (ns, Some(ps.into_boxed_slice()))
                    }
                };
                // 4 nodes: maybe a MOS written as X (sizes kept for `resolve_x_mos`)
                let ((w, l), x, _) = sizes(&params, false);
                let m = params
                    .iter()
                    .filter_map(|t| t.split_once('='))
                    .find(|(k, _)| k.eq_ignore_ascii_case("m"))
                    .and_then(|(_, v)| parse_eng(v))
                    .filter(|&m| m > 0.0)
                    .unwrap_or(1.0);
                let wl = (nodes.len() == 4 && pins.is_none()).then_some((w, l));
                // a resistance-like parameter (`R=`, `Rt=`, `res=`, `resistance=`)
                // of 10T or more opens the instance, whatever its pin count
                // (metal option cells: `XEM a b EMSW R=10T`, 3-pin selectors)
                let mut x = x;
                let mut big = None;
                if let Some(v) = params.iter().filter_map(|t| t.split_once('=')).find(|(k, _)| is_res_key(k)).map(|(_, v)| v) {
                    match parse_eng(v) {
                        Some(r) if r >= RT_OPEN => big = Some(v.to_string()),
                        Some(_) => {}
                        None => x.get_or_insert_with(Default::default).r = Some(v.to_string()),
                    }
                }
                let e = Elem::Inst { name: it.get(toks[0]), nodes, master: it.get(&master), wl, m, pins, params: other_params };
                if let Some(v) = big {
                    return Line::Big(toks[0].to_string(), v, e);
                }
                (e, x, 0)
            }
        }
        c => return Line::Ignored(c.to_ascii_uppercase(), toks[0].to_string()),
    };
    Line::Elem(elem.0, elem.1, elem.2)
}

/// `f` over `items` on all cores, results in input order.
fn par_map<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(items.len());
    if threads <= 1 {
        return items.iter().map(f).collect();
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let slots: Vec<std::sync::Mutex<Option<R>>> = items.iter().map(|_| std::sync::Mutex::new(None)).collect();
    std::thread::scope(|sc| {
        for _ in 0..threads {
            sc.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(x) = items.get(i) else { break };
                let r = f(x);
                *slots[i].lock().unwrap() = Some(r);
            });
        }
    });
    slots.into_iter().map(|m| m.into_inner().unwrap().expect("every item mapped")).collect()
}

/// Name form for lenient lookup: case does not matter (LVS names), and `[n]`
/// is the bus bit `<n>`.
fn loose(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '[' => '<',
            ']' => '>',
            c => c.to_ascii_uppercase(),
        })
        .collect()
}

/// `want` among `names`: the exact name, else the one name equal to it in
/// [`loose`] form. Err(list) when several are equal in loose form.
fn pick<'a, I: IntoIterator<Item = &'a str>>(names: I, want: &str) -> Result<Option<&'a str>, Vec<&'a str>> {
    let lw = loose(want);
    let mut cands: Vec<&str> = vec![];
    for n in names {
        if n == want {
            return Ok(Some(n));
        }
        if loose(n) == lw && !cands.contains(&n) {
            cands.push(n);
        }
    }
    match cands.len() {
        0 => Ok(None),
        1 => Ok(Some(cands[0])),
        _ => Err(cands),
    }
}

/// A `--clock` value resolved by [`Library::resolve_clocks`].
#[derive(Debug, Clone, Default)]
pub struct ClockNames {
    /// The specs to pass on, in the names the netlist uses (`A:B` pairs kept).
    pub specs: Vec<String>,
    /// What was read differently from how it was typed (for stderr).
    pub notes: Vec<String>,
}

impl Library {
    /// The `--top` cell by name: exact, else the one cell whose name differs
    /// only in case. Err with a short list of close names when none or several.
    pub fn resolve_top(&self, top: Option<&str>) -> Result<Option<String>, String> {
        let Some(t) = top else { return Ok(None) };
        let t = t.trim();
        if self.subckts.contains_key(t) {
            return Ok(Some(t.to_string()));
        }
        match pick(self.order.iter().map(String::as_str), t) {
            Ok(Some(n)) => Ok(Some(n.to_string())),
            Ok(None) => {
                let lt = loose(t);
                let near: Vec<&str> = self.order.iter().map(String::as_str).filter(|n| loose(n).contains(&lt)).take(5).collect();
                let hint = if near.is_empty() { String::new() } else { format!(" (cells with that in their name: {})", near.join(" ")) };
                Err(format!("top {t} not found: no .SUBCKT of that name{hint}"))
            }
            Err(c) => Err(format!("top {t} is ambiguous: cells {} differ only in case", c.join(" "))),
        }
    }

    /// Warn about nets of one cell whose names differ only in case (`CK` and
    /// `ck`): SPICE reads them as one net, this tool (like Virtuoso) as two.
    /// Only cells with a lower-case letter in a net name are looked at.
    fn warn_net_case(&mut self) {
        let (mut cells, mut total, mut ex) = (0usize, 0usize, String::new());
        for o in self.order.iter().map(|o| Some(o.as_str())).chain(std::iter::once(None)) {
            let nets = self.cell_nets(o);
            if !nets.iter().any(|n| n.bytes().any(|b| b.is_ascii_lowercase())) {
                continue;
            }
            let mut up: HashMap<String, &str> = HashMap::new();
            let mut here = 0;
            for n in nets {
                if let Some(other) = up.insert(n.to_ascii_uppercase(), n) {
                    here += 1;
                    if ex.is_empty() {
                        ex = format!("{other} / {n} in {}", o.unwrap_or("(top)"));
                    }
                }
            }
            if here > 0 {
                cells += 1;
                total += here;
            }
        }
        if total > 0 {
            self.warnings.push(format!(
                "{total} net name(s) in {cells} cell(s) differ from another net of the same cell only in case (read as different nets, as Virtuoso does; SPICE would join them), e.g. {ex}"
            ));
        }
    }

    /// The elements of the cell `top` (or the top-level lines).
    fn cell_elems(&self, cell: Option<&str>) -> (&[Name], &[Elem]) {
        match cell.and_then(|c| self.subckts.get(c)) {
            Some(s) => (&s.ports, &s.elems),
            None => (&[], &self.top_elems),
        }
    }

    /// Every net name used in a cell (ports, element nodes, strap ends).
    fn cell_nets(&self, cell: Option<&str>) -> Vec<&str> {
        let (ports, elems) = self.cell_elems(cell);
        let mut v: Vec<&str> = ports.iter().map(|p| &**p).collect();
        for e in elems {
            match e {
                Elem::Dev { nodes, .. } | Elem::Inst { nodes, .. } => v.extend(nodes.iter().map(|n| &**n)),
                Elem::Strap { a, b, .. } => {
                    v.push(a);
                    v.push(b);
                }
            }
        }
        v.extend(self.globals.iter().map(String::as_str));
        v.sort_unstable();
        v.dedup();
        v
    }

    /// One net name as typed (`NET`, `XB/XC/NET`, a leading `/`, any case,
    /// `[n]` for `<n>`) -> the name the tools use: the instance path to the
    /// highest cell the net reaches (a port goes up to the net it is joined
    /// to outside) and the net's name there, so `XB/CK` is `CK` when `CK` is
    /// a port of `XB` joined to `CK` above. Errors say what was not found
    /// and, for a net found only inside cells, the instance path to give.
    pub fn resolve_net(&self, top: Option<&str>, typed: &str) -> Result<String, String> {
        let name = typed.trim().trim_start_matches('/');
        if name.is_empty() {
            return Err(format!("empty net name in --clock {typed:?}"));
        }
        let top = self.top_choice(top)?;
        let mut cell: Option<String> = top.clone();
        // (instance name, the nodes of its line) from the top down
        let mut path: Vec<(String, Vec<Name>)> = vec![];
        let segs: Vec<&str> = name.split('/').collect();
        let (last, insts) = segs.split_last().unwrap();
        for (k, seg) in insts.iter().enumerate() {
            let (_, elems) = self.cell_elems(cell.as_deref());
            let found = pick(elems.iter().filter_map(|e| if let Elem::Inst { name, .. } = e { Some(&**name) } else { None }), seg);
            let iname = match found {
                Ok(Some(n)) => n.to_string(),
                Ok(None) => {
                    let at = if k == 0 { format!("the top cell {}", top.as_deref().unwrap_or("(top-level lines)")) } else { format!("{} ({})", insts[..k].join("/"), cell.as_deref().unwrap_or("")) };
                    return Err(format!("--clock {typed}: no instance {seg} in {at}"));
                }
                Err(c) => return Err(format!("--clock {typed}: instances {} differ only in case", c.join(" "))),
            };
            let Some(Elem::Inst { nodes, master, .. }) = elems.iter().find(|e| matches!(e, Elem::Inst { name, .. } if **name == *iname)) else { unreachable!() };
            match self.subckts.get(&**master) {
                Some(m) if m.ports.len() == nodes.len() => {}
                _ => return Err(format!("--clock {typed}: {iname} ({master}) is not a defined cell with matching pins (read as a black box): give a net outside it")),
            }
            path.push((iname, nodes.clone()));
            cell = Some(master.to_string());
        }
        let nets = self.cell_nets(cell.as_deref());
        let mut net = match pick(nets.iter().copied(), last) {
            Ok(Some(n)) => n.to_string(),
            Ok(None) => return Err(self.net_not_found(top.as_deref(), typed, last, &path, cell.as_deref())),
            Err(c) => return Err(format!("--clock {typed}: nets {} differ only in case", c.join(" "))),
        };
        if self.is_global(&net) {
            return Ok(net);
        }
        // a port of the cell is the net it is joined to one level up
        while let Some((_, nodes)) = path.last() {
            let (ports, _) = self.cell_elems(cell.as_deref());
            let Some(k) = ports.iter().position(|p| **p == *net) else { break };
            net = nodes[k].to_string();
            path.pop();
            cell = if path.is_empty() {
                top.clone()
            } else {
                // the master of the instance now last on the path
                let mut c = top.clone();
                for (iname, _) in &path {
                    let (_, elems) = self.cell_elems(c.as_deref());
                    c = elems.iter().find_map(|e| if let Elem::Inst { name, master, .. } = e { (**name == **iname).then(|| master.to_string()) } else { None });
                }
                c
            };
            if self.is_global(&net) {
                return Ok(net);
            }
        }
        let mut out: Vec<&str> = path.iter().map(|(i, _)| i.as_str()).collect();
        out.push(&net);
        Ok(out.join("/"))
    }

    fn net_not_found(&self, top: Option<&str>, typed: &str, last: &str, path: &[(String, Vec<Name>)], cell: Option<&str>) -> String {
        let at = if path.is_empty() {
            format!("the top cell {}", top.unwrap_or("(top-level lines)"))
        } else {
            format!("{} ({})", path.iter().map(|(i, _)| i.as_str()).collect::<Vec<_>>().join("/"), cell.unwrap_or(""))
        };
        // the same name inside cells below: the instance paths to give
        let lw = loose(last);
        let mut hits: Vec<String> = vec![];
        let mut total = 0usize;
        let mut seen: std::collections::HashSet<String> = Default::default();
        let mut q: std::collections::VecDeque<(Option<String>, String)> = Default::default();
        q.push_back((cell.map(str::to_string), path.iter().map(|(i, _)| format!("{i}/")).collect()));
        while let Some((c, pre)) = q.pop_front() {
            let (_, elems) = self.cell_elems(c.as_deref());
            for e in elems {
                let Elem::Inst { name, master, nodes, .. } = e else { continue };
                let Some(m) = self.subckts.get(&**master) else { continue };
                if m.ports.len() != nodes.len() {
                    continue;
                }
                let ipath = format!("{pre}{name}/");
                if seen.insert(master.to_string()) {
                    // nets made inside (not ports: those are named above)
                    if let Some(n) = self.cell_nets(Some(master)).into_iter().find(|n| loose(n) == lw && !m.ports.iter().any(|p| **p == **n)) {
                        total += 1;
                        if hits.len() < 3 {
                            hits.push(format!("{ipath}{n}"));
                        }
                    }
                    q.push_back((Some(master.to_string()), ipath));
                }
            }
        }
        let hint = if hits.is_empty() {
            String::new()
        } else {
            let more = if total > hits.len() { format!(" ({total} cells have one)") } else { String::new() };
            format!("; a net of that name is inside cells below, give its instance path, e.g. --clock {}{more}", hits.join(" or --clock "))
        };
        format!("clock net {typed} not found: no net {last} in {at}{hint}")
    }

    /// Every `--clock` value checked and put in the netlist's names (see
    /// [`Library::resolve_net`]): one net, or a differential pair `T:C` of
    /// two different nets. A supply net is refused (`supply` rule: power,
    /// never a clock).
    pub fn resolve_clocks(&self, top: Option<&str>, cfg: &Config, specs: &[String]) -> Result<ClockNames, String> {
        let mut out = ClockNames::default();
        for spec in specs {
            let legs: Vec<&str> = spec.split(':').collect();
            if legs.len() > 2 || legs.iter().any(|l| l.trim().is_empty()) {
                return Err(format!("--clock {spec:?}: give one net (CK) or a differential pair of two nets (CK_T:CK_C)"));
            }
            let mut got = vec![];
            for leg in &legs {
                let n = self.resolve_net(top, leg)?;
                let last = n.rsplit('/').next().unwrap_or(&n);
                if cfg.is_supply(last) {
                    return Err(format!("--clock {leg}: {n} is a supply net (supply rule in the rules file), never a clock"));
                }
                if n != leg.trim() {
                    out.notes.push(format!("--clock {}: read as {n}", leg.trim()));
                }
                got.push(n);
            }
            if got.len() == 2 && got[0] == got[1] {
                return Err(format!("--clock {spec}: both legs are the same net {}", got[0]));
            }
            let s = got.join(":");
            if out.specs.contains(&s) {
                out.notes.push(format!("--clock {spec}: given more than once, used once"));
                continue;
            }
            out.specs.push(s);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::DevKind;
    use crate::config::Config;
    #[test]
    fn chunked_parse_matches_sequential() {
        let mut t = String::from("* head\n.GLOBAL G1\n");
        for i in 0..200u32 {
            t += &format!(
                ".SUBCKT C{i} A Y VDD VSS\nM1 Y A VSS VSS nch W=1u\n+ L=0.1u\nX1 A Y VDD VSS C{}\n.ends\n.subckt D{i} A $ ü\nR1 A 0 1k\n.ENDS\n",
                i.saturating_sub(1)
            );
        }
        // one chunk = the sequential parse
        let mut seq = super::Library::default();
        seq.parse_chunked(&t, usize::MAX).unwrap();
        let chunks = super::split_chunks(&t, 300);
        assert!(chunks.len() > 10);
        assert_eq!(chunks.concat(), t);
        assert!(chunks[1..].iter().all(|c| c.starts_with(|ch: char| ch.is_ascii_alphabetic() || ch == '.')));
        let mut par = super::Library::default();
        par.parse_chunked(&t, 300).unwrap();
        assert_eq!(seq.order, par.order);
        for n in &seq.order {
            assert_eq!(seq.own_text(n), par.own_text(n));
        }
        assert_eq!(seq.globals, par.globals);
        // and through the threaded entry point: the second copy redefines every
        // subckt (one warning each, listed once)
        let lib = super::parse_all(&[t.clone(), t], &Config::default()).unwrap();
        assert_eq!(lib.order.len(), seq.order.len());
        assert_eq!(lib.warnings.iter().filter(|w| w.contains("defined twice")).count(), seq.order.len());
    }

    /// Netlist problems are warnings, not a failed run: undefined master,
    /// pin-count mismatch, another letter case, recursion, missing `.ENDS`,
    /// `PARAM:` on `.SUBCKT`, `M=` multiplier.
    #[test]
    fn netlist_problems_are_warnings() {
        let t = "\
.SUBCKT INV A Y VDD VSS PARAM: wp=1u
MP Y A VDD VDD pch W=1u L=0.1u M=4
MN Y A VSS VSS nch W=1u L=0.1u
.ENDS
.SUBCKT LOOPY A VDD VSS
XL A VDD VSS LOOPY
.SUBCKT TOP A Y VDD VSS
X1 A Y VDD VSS inv
X2 A Z VDD VSS NOSUCH
X3 A VDD VSS INV
XR A VDD VSS LOOPY
.ENDS
";
        let lib = super::parse_all(&[t.to_string()], &Config::default()).unwrap();
        let w = lib.warnings.join("\n");
        for k in ["no .ENDS", "using INV", "4 ports but 1 instance(s) give 3 pins", "recursive"] {
            assert!(w.contains(k), "missing warning {k:?} in:\n{w}");
        }
        // undefined masters are listed for the tools to stop on (not warned)
        let cfg = Config::parse("nmos = nch\npmos = pch").unwrap();
        let u = lib.undefined_masters(Some("TOP"), &cfg).unwrap();
        assert_eq!(u.len(), 1);
        assert_eq!((u[0].master.as_str(), u[0].instances, &u[0].pins[..]), ("NOSUCH", 1, &[4][..]));
        assert_eq!(u[0].example, "in TOP: X2 A Z VDD VSS NOSUCH");
        let f = lib.flatten(Some("TOP"), &crate::config::Config::default()).unwrap();
        // X1 flattened (2 MOS, P with W = 4 x 1u), X2 / X3 unresolved, XR empty
        assert_eq!(f.devices.len(), 2);
        assert!((f.devices[0].w - 4e-6).abs() < 1e-12);
        assert_eq!(f.unresolved.len(), 2);
    }

    /// Issue #46: `XM1 d g s b pmos_model ...` (X prefix, master = model name,
    /// nettran style) is a MOS when the master matches a nmos/pmos rule and is
    /// not a subckt; without rules, or with a subckt of that name, it stays an
    /// instance.
    #[test]
    fn x_line_with_model_master_is_mos() {
        let t = "\
.SUBCKT T in out vdd vss
XM1 out in vdd vdd pmos_model l=16e-9 nfin=4 w=2u m=2
XM2 out in vss vss nmos_model l=p_l nfin=4
XC1 vss in vss vss nmos_model
XB out in vss nmos_model
.ENDS
";
        let cfg = Config::parse("nmos = n.*\npmos = p.*\n").unwrap();
        let lib = super::parse_all(&[t.to_string()], &cfg).unwrap();
        let w = lib.warnings.join("\n");
        let u = lib.undefined_masters(Some("T"), &cfg).unwrap();
        assert_eq!(u.iter().map(|x| x.master.as_str()).collect::<Vec<_>>(), ["nmos_model"], "XB only");
        assert!(w.contains("X instance(s) of pmos_model read as MOS"), "{w}");
        assert!(w.contains("nmos_model matches a MOS rule but 1 X instance(s) give 3 pins"), "{w}");
        let f = lib.flatten(Some("T"), &cfg).unwrap();
        let kinds: Vec<_> = f.devices.iter().map(|d| (d.name.as_str(), d.kind)).collect();
        assert_eq!(kinds, [("XM1", DevKind::Mos), ("XM2", DevKind::Mos), ("XC1", DevKind::Cap)]);
        let p = &f.devices[0];
        assert_eq!(&*p.model, "pmos_model");
        assert_eq!(cfg.model_is_p(&p.model), Some(true));
        assert!((p.w - 4e-6).abs() < 1e-12 && (p.l - 16e-9).abs() < 1e-15);
        assert_eq!(f.name(p.pins[0]), "out");
        assert_eq!(f.name(p.pins[1]), "in");
        assert_eq!(f.unresolved.len(), 1); // XB
        // no model rules: unchanged (undefined master)
        let lib = super::parse_all(&[t.to_string()], &Config::default()).unwrap();
        let u = lib.undefined_masters(Some("T"), &Config::default()).unwrap();
        assert!(u.iter().any(|x| x.master == "pmos_model"));
        // a subckt of that name wins (flattened as usual)
        let wrap = format!("{t}.SUBCKT PMOS_MODEL d g s b\nMP d g s b pch\n.ENDS\n");
        let lib = super::parse_all(&[wrap], &cfg).unwrap();
        assert!(!lib.warnings.join("\n").contains("pmos_model read as MOS"));
    }

    /// Issue #61: `X` resistors / capacitors of an undefined model master become
    /// devices through the `res` / `cap` rules (2 or 3 nodes); otherwise they stay
    /// empty instances and cut the cell.
    #[test]
    fn x_line_res_cap_rules() {
        let t = "\
.SUBCKT RSW t1 t2 t3
XR1 t1 t3 rppoly w=1u l=2u
XR2 t2 t3 sub rppoly
XC1 t3 0 cmim
XC2 t1 t2 t3 sub cmim
XB t1 t2 t3 $PINS a=t1 b=t2 rppoly
.ENDS
";
        let cfg = Config::parse("res = rp.*\ncap = cm.*\n").unwrap();
        let lib = super::parse_all(&[t.to_string()], &cfg).unwrap();
        let w = lib.warnings.join("\n");
        assert!(w.contains("X instance(s) of rppoly read as resistor (rppoly matches a res rule"), "{w}");
        assert!(w.contains("X instance(s) of cmim read as capacitor"), "{w}");
        assert!(w.contains("cmim matches a capacitor rule but 1 X instance(s) give 4 pins"), "{w}");
        let f = lib.flatten(Some("RSW"), &cfg).unwrap();
        let devs: Vec<_> = f.devices.iter().map(|d| (d.name.as_str(), d.kind, f.name(d.pins[0]).to_string(), f.name(d.pins[1]).to_string())).collect();
        assert_eq!(
            devs,
            [
                ("XR1", DevKind::Res, "t1".to_string(), "t3".to_string()),
                ("XR2", DevKind::Res, "t2".to_string(), "t3".to_string()),
                ("XC1", DevKind::Cap, "t3".to_string(), "0".to_string()),
            ]
        );
        // one master matching two rules is left alone, with a warning
        let both = Config::parse("res = r.*|c.*\ncap = cm.*\n").unwrap();
        let lib = super::parse_all(&[t.to_string()], &both).unwrap();
        assert!(lib.warnings.join("\n").contains("cmim matches more than one of the nmos/pmos/res/cap rules"));
    }
    #[test]
    fn numbers_and_expressions() {
        use super::{eval_expr, parse_eng};
        let close = |a: Option<f64>, b: f64| a.is_some_and(|a| (a - b).abs() <= 1e-9 * b.abs().max(1e-30));
        for (t, v) in [("1u", 1e-6), ("0.5um", 0.5e-6), ("2MEG", 2e6), ("1e-6", 1e-6), ("100n", 1e-7), ("3M", 3e-3), ("1mil", 25.4e-6), ("1.5E+3", 1500.0), ("20T", 2e13)] {
            assert!(close(parse_eng(t), v), "{t}");
        }
        // trailing text is not a number (it was read as 2 before)
        for t in ["2*wp", "wp", "1u+1n", "", "'1u'"] {
            assert_eq!(parse_eng(t), None, "{t}");
        }
        let env = |n: &str| match n {
            "wp" => Some(2e-6),
            "k" => Some(3.0),
            _ => None,
        };
        for (t, v) in [("'2*wp'", 4e-6), ("{k*wp}", 6e-6), ("(wp+1u)/k", 1e-6), ("max(wp,5u)", 5e-6), ("-k+4", 1.0), ("k**2", 9.0), ("k^2", 9.0), ("\"WP\"", 2e-6), ("sqrt(4)*1n", 2e-9)] {
            assert!(close(eval_expr(t, &env), v), "{t}: {:?}", eval_expr(t, &env));
        }
        for t in ["nope*2", "2*", "max(1)", "(1u", "1u)"] {
            assert_eq!(eval_expr(t, &env), None, "{t}");
        }
    }

    /// `M=` on an `X` line multiplies every MOS under it (two levels here).
    #[test]
    fn instance_multiplier_scales_devices() {
        let t = "\
.SUBCKT INV a y VDD VSS
MP y a VDD VDD m0 W=2u L=0.1u
MN y a VSS VSS m0 W=1u L=0.1u M=3
.ENDS
.SUBCKT BUF a y VDD VSS
X1 a b VDD VSS INV m=2
X2 b y VDD VSS INV
.ENDS
.SUBCKT TOP a y VDD VSS
XB a y VDD VSS BUF M=4
.ENDS
";
        let lib = super::parse_all(&[t.to_string()], &Config::default()).unwrap();
        let f = lib.flatten(Some("TOP"), &Config::default()).unwrap();
        let w: Vec<(String, f64)> = f.devices.iter().map(|d| (d.name.clone(), (d.w * 1e7).round() / 10.0)).collect();
        assert_eq!(w, [("XB/X1/MP".into(), 16.0), ("XB/X1/MN".into(), 24.0), ("XB/X2/MP".into(), 8.0), ("XB/X2/MN".into(), 12.0)]);
    }

    /// Lines that cannot be read are warnings, never a failed run; and what
    /// the reader skipped or guessed is listed.
    #[test]
    fn unread_input_is_warned() {
        let t = "\
+ W=1u
.SUBCKT A a y VDD VSS
M1 y a VSS
MP y a VDD VDD m0 W=wq L=0.1u
MN y a VSS VSS nfet L=16n nfin=4 nf=2
MZ y a VSS VSS nfet L=16n
R1 a
XE a y STUB
XP INV $PINS a=a q=y
.ENDS
.ENDS
.SUBCKT STUB a b
.ENDS
.SUBCKT INV a y VDD VSS
MP y a VDD VDD m0 W=2u L=0.1u
.ENDS
.SUBCKT B a VDD VSS wq=1u
XA a b VDD VSS A
.ENDS
.SUBCKT C a VDD VSS
XB a VDD VSS B wq=3u
XB2 a VDD VSS B M=2
.ENDS
";
        let lib = super::parse_all(&[t.to_string()], &Config::default()).unwrap();
        let w = lib.warnings.join("\n");
        for k in [
            "2 malformed line(s) skipped, e.g. in A: MOS line with fewer than 4 nodes",
            "1 .ENDS with no open subckt (after A)",
            "1 '+' continuation line(s)",
            "1 parameter value(s) could not be evaluated (a resistance among them is read as a short; sizes are not used), e.g. A/MP W=wq",
            "subckt STUB has nothing inside: 1 instance(s)",
            "$PINS of 1 instance(s) of INV leave a port open or name a pin INV does not have",
        ] {
            assert!(w.contains(k), "missing {k:?} in:\n{w}");
        }
        // `wq=3u` on XB changes no size of B: no variant, no warning
        assert!(!w.contains("parameter values"), "{w}");
        let f = lib.flatten(Some("A"), &Config::default()).unwrap();
        let mn = f.devices.iter().find(|d| d.name == "MN").unwrap();
        assert_eq!(mn.w, 8.0);
    }

    #[test]
    fn include_with_env_var() {
        let d = std::env::temp_dir().join(format!("lf_inc_{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("cells.cdl"), "\u{feff}.SUBCKT INV a y VDD VSS\nMP y a VDD VDD m0 W=2u L=0.1u\n.ENDS\n").unwrap();
        std::fs::write(d.join("top.cdl"), ".INCLUDE '$LF_INC_DIR/cells.cdl' $ the cells\n.include \"${LF_NOT_SET_X}/x.cdl\"\n.SUBCKT T a y VDD VSS\nX1 a y VDD VSS INV\n.ENDS\n").unwrap();
        std::env::set_var("LF_INC_DIR", &d);
        let (texts, warn) = super::read_netlists(&[d.join("top.cdl").to_string_lossy().into_owned()]).unwrap();
        assert_eq!(texts.len(), 2);
        assert!(texts[0].starts_with(".SUBCKT INV"), "byte order mark dropped");
        assert!(warn.iter().any(|w| w.contains("$LF_NOT_SET_X, which is not set")), "{warn:?}");
        let lib = super::parse_all(&texts, &Config::default()).unwrap();
        assert!(lib.warnings.is_empty(), "{:?}", lib.warnings);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A resistor or an instance whose resistance-like parameter (`R`, `Rt`,
    /// `res`, `resistance`, any pin count) is 10T or more is open, always:
    /// no rule, no stop, one warning with the count; smaller ones stay.
    #[test]
    fn resistor_of_10t_is_open() {
        let t = "\
.PARAM rbig=10T rsm=1k
.SUBCKT T a b c
R1 a b 10T
R2 a b R=1e13
R3 a b rpoly '2*rbig'
R4 a b 9.9T
R5 a c 1k
R6 b c R=rsm
XR7 a b RM R=10T
XR8 a b RM r=rbig
XR9 a b c RM R=1k
XE1 a b c RM R=10T
XE2 a b c RM Rt=20T
XE3 a b RM2 res=10T
XE4 a b c RM resistance='rbig'
XE5 a b RM2 Rt=rbig
XE6 a b RM2 RT=1e14
XE7 a b RM2 Rt=1
.ENDS
.SUBCKT RM a b c
R1 a b 1k
.ENDS
.SUBCKT RM2 a b
R1 a b 1k
.ENDS
";
        let lib = super::parse_all(&[t.to_string()], &Config::default()).unwrap();
        assert!(lib.undefined_masters(Some("T"), &Config::default()).unwrap().is_empty());
        let w = lib.warnings.join("\n");
        assert!(w.contains("11 element(s) with a resistance of 10T or more read as open (not connected): T/R1=10T, "), "{w}");
        let f = lib.flatten(Some("T"), &Config::default()).unwrap();
        let names: Vec<&str> = f.devices.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["R4", "R5", "R6", "XR9/R1"]);
        // XE7 (Rt=1) is a closed strap: a and b are one net
        assert_eq!(f.net("a"), f.net("b"));
        // without it, nothing joins a and b (XE1 / XR7 etc. are open)
        let lib = super::parse_all(&[t.replace("XE7 a b RM2 Rt=1\n", "")], &Config::default()).unwrap();
        let f = lib.flatten(Some("T"), &Config::default()).unwrap();
        assert_ne!(f.net("a"), f.net("b"));
        assert_ne!(f.net("a"), f.net("c"));
    }
}
