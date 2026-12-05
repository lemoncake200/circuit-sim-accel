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
//! short:t1,t3    = RSW.*              # custom cells: these pins are one net (rest not connected)
//! cut            = DUMMY_.*           # custom cells: not connected at all
//! switch         = EM.*               # custom cells: R / Rt / res / resistance >= 10T open, else short
//! switch:1,3     = EMSEL.*            # ... between these pins (name or 1-based position)
//! open_10t       = FUSEBOX/R.*        # elements of 10T or more: open (CELL/ELEMENT)
//! short_10t      = OPT/XR1            # ... short (first two nodes are one net)
//! rail_high      = VBN|VREF.*         # supply nets that are high / low (original
//! rail_low       = VBBN               #   names), when R2 cannot tell (gate only)
//! ```
//!
//! `rail_high` / `rail_low` give a supply net's level by its original name
//! (the name where the net is made, as for `supply`). They decide before R2
//! (bulk / source use); a net matching both is not decided. Meant for bias
//! and reference rails that only reach MOS gates, which R2 leaves unknown (X).
//!
//! An element with a resistance of 10T or more (`R` line, `X .. Rt=` strap,
//! `X` instance with `R=` / `Rt=` / `res=` / `resistance=`) is not read as open
//! or short by the tools: a cell rule of its master (`X` instance), or an
//! `open_10t` / `short_10t` rule on `CELL/ELEMENT` (the subckt the line is
//! written in, `(top)` outside any) decides; otherwise the tools stop and list
//! it like an undefined cell (`--allow-undefined`: read as open).
//!
//! Cell rules (`short`, `cut`, `switch`) apply to every instance of a matching
//! master, defined or not; the instance's contents are not used. Pins are the
//! master's port names, or 1-based positions on the instance line; without a
//! pin list, `short` joins all pins and `switch` needs exactly two. A `switch`
//! takes its resistance from the instance line, else from the master's
//! parameter default. See `cdl::Library::apply_cells`. A master that is neither
//! defined nor covered by a rule makes the tools stop and list it with a stub of
//! these lines (`latchfind --check`), unless `--allow-undefined` is given.
//!
//! A black-boxed instance is not flattened. Its ports are tied to one hub net
//! by influence-only edges: PLL / clock reachability passes through it, but it
//! never forms loops and never propagates clock-likeness.
//!
//! Note: these are regexes, so a glob like `SG_INV*` is written `SG_INV.*`.
//! Standard-cell matches are recorded per instance with their type; the plan is
//! to use them as precomputed summaries / function cross-checks.
//!
//! Model patterns are the only source of P/N: a MOS whose model matches
//! neither is unknown, and the tools stop on it before the analysis (like an
//! undefined cell) unless `--allow-undefined`.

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
    /// Custom cells: `short` / `cut` / `switch` rules, first match wins.
    pub cells: Vec<CellRule>,
    /// Elements of 10T or more by `CELL/ELEMENT`: open / short.
    pub open_10t: Vec<Regex>,
    pub short_10t: Vec<Regex>,
    /// Supply levels given by the user (original net names).
    pub rail_high: Vec<Regex>,
    pub rail_low: Vec<Regex>,
}

/// What a custom cell is (see the module doc).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellKind {
    Short,
    Cut,
    Switch,
}

#[derive(Debug, Clone)]
pub struct CellRule {
    pub kind: CellKind,
    /// port names or 1-based positions; empty = default (see the module doc)
    pub pins: Vec<String>,
    pub re: Regex,
}

fn whole(p: &str) -> Result<Regex, String> {
    Regex::new(&format!("^(?:{})$", p.trim())).map_err(|e| format!("bad regex {p:?}: {e}"))
}

impl Default for Config {
    fn default() -> Self {
        Config { supply: vec![whole("[Vv].*").unwrap()], nmos: vec![], pmos: vec![], std_cell: vec![], blackbox: vec![], res: vec![], cap: vec![], open: vec![], cells: vec![], open_10t: vec![], short_10t: vec![], rail_high: vec![], rail_low: vec![] }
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
                "open_10t" => c.open_10t.push(re),
                "short_10t" => c.short_10t.push(re),
                "rail_high" => c.rail_high.push(re),
                "rail_low" => c.rail_low.push(re),
                k if k.starts_with("std_cell.") => c.std_cell.push((k["std_cell.".len()..].to_string(), re)),
                k if ["short", "cut", "switch"].contains(&k.split(':').next().unwrap_or("").trim()) => {
                    let (kind, pins) = k.split_once(':').unwrap_or((k, ""));
                    let kind = match kind.trim() {
                        "short" => CellKind::Short,
                        "cut" => CellKind::Cut,
                        _ => CellKind::Switch,
                    };
                    let pins: Vec<String> = pins.split([',', ' ']).map(str::trim).filter(|p| !p.is_empty()).map(str::to_string).collect();
                    if kind == CellKind::Cut && !pins.is_empty() {
                        return Err(format!("line {}: cut takes no pin list", no + 1));
                    }
                    c.cells.push(CellRule { kind, pins, re });
                }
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

    /// [`crate::cdl::Library::rail_masks`] bits for a supply's original name
    /// from `rail_high` / `rail_low` (0 = no rule).
    pub fn rail_bits(&self, net: &str) -> u8 {
        let mut b = 0;
        if self.rail_high.iter().any(|r| r.is_match(net)) {
            b |= crate::cdl::RAIL_USER_H;
        }
        if self.rail_low.iter().any(|r| r.is_match(net)) {
            b |= crate::cdl::RAIL_USER_L;
        }
        b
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
        self.open.iter().any(|r| r.is_match(subckt))
    }

    /// The first custom-cell rule matching a master name.
    pub fn cell_rule(&self, master: &str) -> Option<&CellRule> {
        self.cells.iter().find(|r| r.re.is_match(master))
    }

    pub fn is_blackbox(&self, subckt: &str) -> bool {
        self.blackbox.iter().any(|r| r.is_match(subckt))
    }

    /// Gate type of a standard cell subckt ("" = untyped), None = not standard.
    pub fn std_cell_type(&self, subckt: &str) -> Option<&str> {
        self.std_cell.iter().find(|(_, r)| r.is_match(subckt)).map(|(t, _)| t.as_str())
    }
}
