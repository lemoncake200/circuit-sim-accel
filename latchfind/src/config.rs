//! Name rules supplied by the user (the *only* place names are interpreted).
//!
//! Text format, one rule per line, `#` comments, repeated keys accumulate.
//! Every pattern must match the WHOLE name (it is wrapped in `^(?:...)$`).
//!
//! ```text
//! supply   = V.*            # net names that are supplies (default: V.*)
//! nmos     = nch.*|nmos.*   # MOS model names that are NMOS
//! pmos     = pch.*|pmos.*   # MOS model names that are PMOS
//! res      = rppoly.*|rm.*  # `X` lines (2 or 3 nodes) of an undefined master that are resistors
//! cap      = cmim.*|cfmom.* # ... that are capacitors
//! std_cell.INV   = SG_INV.*|C_INV.*   # standard gates per type (subckt names)
//! std_cell.NAND2 = SG_ND2.*
//! std_cell       = SG_.*              # untyped standard cell
//! blackbox       = ARRAY_.*|ANA_.*    # subckts not flattened (cell arrays, analog macros)
//! open           = PLL_.*|DLL_.*      # --cone: always expand (clocks generated behind storage)
//! ```
//!
//! A black-boxed instance is not flattened. Its ports are tied to one hub net
//! by influence-only edges: PLL / clock reachability passes through it, but it
//! never forms loops and never propagates clock-likeness.
//!
//! Note: these are regexes, so a glob like `SG_INV*` is written `SG_INV.*`.
//! Standard-cell matches are recorded per instance with their type; the plan is
//! to use them as precomputed summaries / function cross-checks.
//!
//! Model patterns decide P/N directly. Structural inference still runs on every
//! device: it types devices whose model matches no pattern and it cross-checks
//! the patterns (disagreements are counted in `TypingStats::model_mismatch`).

use regex::Regex;

#[derive(Debug, Clone)]
pub struct Config {
    pub supply: Vec<Regex>,
    pub nmos: Vec<Regex>,
    pub pmos: Vec<Regex>,
    /// (gate type, pattern); type is "" when untyped.
    pub std_cell: Vec<(String, Regex)>,
    pub blackbox: Vec<Regex>,
    /// `X` lines whose master is not a defined subckt and matches one of these
    /// are read as a resistor (`res`) or a capacitor (`cap`) between their first
    /// two nodes (a third node, the substrate / bulk, is ignored).
    pub res: Vec<Regex>,
    pub cap: Vec<Regex>,
    /// `--cone` mode: subckts always expanded (e.g. PLL/DLL, whose output clock
    /// is generated behind storage and is not reached by clock propagation).
    pub open: Vec<Regex>,
}

fn whole(p: &str) -> Result<Regex, String> {
    Regex::new(&format!("^(?:{})$", p.trim())).map_err(|e| format!("bad regex {p:?}: {e}"))
}

impl Default for Config {
    fn default() -> Self {
        Config { supply: vec![whole("[Vv].*").unwrap()], nmos: vec![], pmos: vec![], std_cell: vec![], blackbox: vec![], res: vec![], cap: vec![], open: vec![] }
    }
}

impl Config {
    pub fn parse(text: &str) -> Result<Config, String> {
        let mut c = Config { supply: vec![], ..Default::default() };
        for (no, raw) in text.lines().enumerate() {
            let line = raw.split(" #").next().unwrap_or("").trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (k, v) = line.split_once('=').ok_or(format!("line {}: expected key = regex", no + 1))?;
            let re = whole(v)?;
            match k.trim() {
                "supply" => c.supply.push(re),
                "nmos" => c.nmos.push(re),
                "pmos" => c.pmos.push(re),
                "std_cell" => c.std_cell.push((String::new(), re)),
                "blackbox" => c.blackbox.push(re),
                "res" => c.res.push(re),
                "cap" => c.cap.push(re),
                "open" => c.open.push(re),
                k if k.starts_with("std_cell.") => c.std_cell.push((k["std_cell.".len()..].to_string(), re)),
                other => return Err(format!("line {}: unknown key {other}", no + 1)),
            }
        }
        if c.supply.is_empty() {
            c.supply = Config::default().supply;
        }
        Ok(c)
    }

    /// Supply-named net; node `0` (SPICE ground) always is.
    pub fn is_supply(&self, net: &str) -> bool {
        net == "0" || self.supply.iter().any(|r| r.is_match(net))
    }

    /// Some(true) = PMOS, Some(false) = NMOS, None = unknown model.
    pub fn model_is_p(&self, model: &str) -> Option<bool> {
        let n = self.nmos.iter().any(|r| r.is_match(model));
        let p = self.pmos.iter().any(|r| r.is_match(model));
        match (n, p) {
            (true, false) => Some(false),
            (false, true) => Some(true),
            _ => None,
        }
    }

    pub fn is_open(&self, subckt: &str) -> bool {
        let subckt = crate::cdl::base_name(subckt);
        self.open.iter().any(|r| r.is_match(subckt))
    }

    pub fn is_blackbox(&self, subckt: &str) -> bool {
        let subckt = crate::cdl::base_name(subckt);
        self.blackbox.iter().any(|r| r.is_match(subckt))
    }

    /// Gate type of a standard cell subckt ("" = untyped), None = not standard.
    pub fn std_cell_type(&self, subckt: &str) -> Option<&str> {
        let subckt = crate::cdl::base_name(subckt);
        self.std_cell.iter().find(|(_, r)| r.is_match(subckt)).map(|(t, _)| t.as_str())
    }
}
