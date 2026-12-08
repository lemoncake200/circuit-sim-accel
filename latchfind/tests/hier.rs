//! `--hier` (per-master analysis, reused per instance) must give the same latch
//! list as a full flatten.
use latchfind::{analysis::analyze, cache::CccCache, cdl, circuit::Circuit, cone::ConeState, config::Config, hier::Hier, latches};

/// The test netlists name their MOS models `nch*` / `pch*`: P / N comes only
/// from these model rules (sizes are never used).
#[allow(dead_code)]
fn models_parse(extra: &str) -> Result<Config, String> {
    Config::parse(&format!("nmos = nch.*\npmos = pch.*\n{extra}"))
}


/// Derived roots are numbered per level (and path-prefixed) in `--hier`.
fn sorted(s: &str) -> Vec<String> {
    let mut v: Vec<String> = s.lines().map(norm_roots).collect();
    v.sort();
    v
}

fn both(case: &str, cfg: &Config) -> (Vec<String>, Vec<String>) {
    both_with(case, cfg, &["CK"])
}

fn both_with(case: &str, cfg: &Config, clocks: &[&str]) -> (Vec<String>, Vec<String>) {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/netlists/");
    let texts = vec![
        std::fs::read_to_string(format!("{dir}cells.cdl")).unwrap(),
        std::fs::read_to_string(format!("{dir}{case}.cdl")).unwrap(),
    ];
    let clocks: Vec<String> = clocks.iter().map(|c| c.to_string()).collect();
    let lib = cdl::parse_all(&texts, cfg).unwrap();
    let flat = lib.flatten(Some("TOP"), cfg).unwrap();
    let ckt = Circuit::build(flat, cfg);
    let rep = analyze(&ckt, &clocks).unwrap();
    // the report renders every core (a root index of MULTI must not be looked up)
    let _ = rep.render(&ckt);
    let recs = latches::latches(&ckt, &rep, false);
    let full = sorted(&latches::to_jsonl(&ckt, &rep, &recs));
    let mut cache = CccCache::default();
    let h = Hier::run(&lib, Some("TOP"), cfg, &clocks, &mut cache, &mut ConeState::default(), false, false).unwrap();
    let mut buf = vec![];
    h.write_latches(&mut buf).unwrap();
    (full, sorted(&String::from_utf8(buf).unwrap()))
}

fn norm_roots(l: &str) -> String {
    let mut o = String::new();
    for (k, part) in l.split('"').enumerate() {
        if k > 0 {
            o.push('"');
        }
        let last = part.rsplit('/').next().unwrap_or(part);
        if (last.starts_with("OSC") || last.starts_with("DIV")) && last[3..].chars().all(|c| c.is_ascii_digit()) && last.len() > 3 {
            o.push_str(&last[..3]);
        } else {
            o.push_str(part);
        }
    }
    o
}

#[test]
fn hier_matches_full_flatten() {
    let mut bad = vec![];
    for case in [
        "t_tglat", "t_c2lat", "t_divider", "t_domino", "t_sa", "t_ls", "t_broadcast", "t_dialect", "t_gated",
        "t_diffrx", "t_wide", "t_cone_loops", "t_cone_osc", "t_xorsrc", "t_xor9", "t_chop", "t_ckchain",
        "t_jam_cells", "t_ls_clock", "t_saff_selfreset",
    ] {
        let (mut full, mut h) = both(case, &models_parse("").unwrap());
        // the one-shot's keeper pair drives the clock pin of the TG latch
        // cell: --hier names that reader by the closed cell's output port
        // (`Q`), the flat run by the net inside it (`XL/n1`)
        if ["t_xorsrc", "t_xor9"].contains(&case) {
            for v in [&mut full, &mut h] {
                for l in v.iter_mut() {
                    let (a, b) = l.split_once("\"out\":").unwrap();
                    let (_, c) = b.split_once("],").unwrap();
                    *l = format!("{a}{c}");
                }
            }
        }
        if full != h {
            bad.push(format!("{case}:\n  full {full:#?}\n  hier {h:#?}"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Clocked write stacks / TGs into a storage loop built from INV / NAND child
/// cells (jam latch and siblings). Regression: `--hier` found none of them.
#[test]
fn jam_latch_on_cell_keeper() {
    let (full, h) = both("t_jam_cells", &models_parse("").unwrap());
    assert_eq!(full, h);
    assert_eq!(full.len(), 6, "{full:#?}");
}

/// A level shifter on a clock path (in / inb carry the clock and its complement,
/// inline, as its own cell, behind a clock gate) passes the clock: it holds no
/// state under the clock. Regression: it was storage and the clock stopped there.
#[test]
fn level_shifter_passes_clock() {
    let (full, h) = both("t_ls_clock", &models_parse("").unwrap());
    assert_eq!(full, h);
    // the level shifters are pass stages (R6), not latches; the latches
    // behind them are latches of CK, phase unknown (the shifter's fight is X)
    assert_eq!(full.len(), 3, "{full:#?}");
    assert!(full.iter().all(|l| l.contains("\"class\":\"ClockedOther\"") && l.contains("\"root\":\"CK\",\"inverted\":null")), "{full:#?}");
}

/// A latch whose one ctrl net carries two roots (a CK / WCK mux selected by data):
/// no single root conditions it. Regression (full-chip `--hier` run): the latch
/// writers and the report indexed `rep.roots` with `MULTI` (usize::MAX) and panicked.
#[test]
fn latch_on_multi_root_ctrl() {
    let (full, h) = both_with("t_multi", &models_parse("").unwrap(), &["CK", "WCK"]);
    assert_eq!(full, h);
    assert_eq!(full.len(), 1, "{full:#?}");
    assert!(full[0].contains("\"class\":\"ClockedOther\",\"root\":null"), "{}", full[0]);
    // several roots: no phase (no review code; the goal is which latches a clock controls)
    assert!(full[0].contains("\"inverted\":null"), "{}", full[0]);
}

/// A repeated hierarchy: same latches as a full flatten, while no level built
/// is more than a fraction of the flattened circuit (the MAT arrays are built
/// once, not once per instance).
#[test]
fn hier_builds_each_master_once() {
    let (full, h) = both("t_hier_deep", &models_parse("").unwrap());
    assert_eq!(full, h);
    assert!(!full.is_empty());
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/netlists/");
    let texts = vec![
        std::fs::read_to_string(format!("{dir}cells.cdl")).unwrap(),
        std::fs::read_to_string(format!("{dir}t_hier_deep.cdl")).unwrap(),
    ];
    let lib = cdl::parse_all(&texts, &models_parse("").unwrap()).unwrap();
    let cfg = models_parse("").unwrap();
    let flat = lib.flatten(Some("TOP"), &cfg).unwrap();
    let mut cache = CccCache::default();
    let hh = Hier::run(&lib, Some("TOP"), &cfg, &["CK".to_string()], &mut cache, &mut ConeState::default(), false, false).unwrap();
    assert!(hh.stats.max_devices * 10 < flat.devices.len(), "{:?} vs {} flat devices", hh.stats, flat.devices.len());
}

/// A PLL in its own cell (with and without an `open` rule): the same latches
/// as a full flatten; its VCO is never a root (R4).
#[test]
fn hier_pll_cell_matches_full() {
    for cfg in [models_parse("open = PLL\n").unwrap(), models_parse("").unwrap()] {
        let (full, h) = both("t_pll_sub", &cfg);
        assert_eq!(full, h);
        assert!(!h.iter().any(|l| l.contains("\"storage\":[\"XL/n1\"")), "{h:?}");
    }
}

/// Rings (one behind the PLL's charge pump, one on its own) are listed (flat
/// and --hier), never used as roots (R4).
#[test]
fn free_oscillator_is_listed() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/netlists/");
    let texts = vec![
        std::fs::read_to_string(format!("{dir}cells.cdl")).unwrap(),
        std::fs::read_to_string(format!("{dir}t_pll.cdl")).unwrap(),
    ];
    let cfg = models_parse("").unwrap();
    let clocks = vec!["CK".to_string()];
    let lib = cdl::parse_all(&texts, &models_parse("").unwrap()).unwrap();
    let ckt = Circuit::build(lib.flatten(Some("TOP"), &cfg).unwrap(), &cfg);
    let rep = analyze(&ckt, &clocks).unwrap();
    let flat: Vec<Vec<String>> =
        rep.free_oscillators().iter().map(|l| l.iter().map(|&n| ckt.flat.name(n).to_string()).collect()).collect();
    assert_eq!(flat.len(), 2, "{flat:?}");
    let mut cache = CccCache::default();
    let h = Hier::run(&lib, Some("TOP"), &cfg, &clocks, &mut cache, &mut ConeState::default(), false, false).unwrap();
    let hl = h.free_oscillators_all();
    let mut a: Vec<Vec<String>> = flat.into_iter().map(|mut v| {
        v.sort();
        v
    }).collect();
    let mut b: Vec<Vec<String>> = hl.into_iter().map(|(_, mut v)| {
        v.sort();
        v
    }).collect();
    a.sort();
    b.sort();
    assert_eq!(a, b);
}

/// A full-chip-shaped netlist from `benches/gen_chip.py` (std-cell levels with
/// buffer-cell clock trees 30 cells deep, ICG, TG clock mux, divider, enabled
/// ring oscillator, VREF receiver, thousands of X lines, lower-case master
/// names, `M=` / parameters on X lines): the same latches as a full flatten.
/// Generated with `gen_chip.py --mats 0 --peri 120 --flat-cells 1200
/// --variants 40 --bus 128 --chain 30`.
#[test]
fn hier_matches_full_flatten_on_chip_shape() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/netlists/");
    let texts = vec![std::fs::read_to_string(format!("{dir}t_chip_small.cdl")).unwrap()];
    let cfg = models_parse("supply = V.*\nnmos = nch.*\npmos = pch.*\n").unwrap();
    let clocks = vec!["CK".to_string(), "WCK".to_string()];
    let lib = cdl::parse_all(&texts, &cfg).unwrap();
    let flat = lib.flatten(Some("CHIP"), &cfg).unwrap();
    let ckt = Circuit::build(flat, &cfg);
    let rep = analyze(&ckt, &clocks).unwrap();
    let recs = latches::latches(&ckt, &rep, false);
    let full = sorted(&latches::to_jsonl(&ckt, &rep, &recs));
    let mut cache = CccCache::default();
    let h = Hier::run(&lib, Some("CHIP"), &cfg, &clocks, &mut cache, &mut ConeState::default(), false, false).unwrap();
    let mut buf = vec![];
    h.write_latches(&mut buf).unwrap();
    let hier = sorted(&String::from_utf8(buf).unwrap());
    assert!(full.len() > 1000, "{} latches", full.len());
    let missing: Vec<&String> = full.iter().filter(|l| !hier.contains(l)).take(5).collect();
    let extra: Vec<&String> = hier.iter().filter(|l| !full.contains(l)).take(5).collect();
    assert!(missing.is_empty() && extra.is_empty(), "missing {missing:#?}\nextra {extra:#?}");
    // no level is a flattened copy of the std-cell levels: flops stay closed
    assert!(h.stats.max_devices < 5_000, "largest level {} devices", h.stats.max_devices);
}

/// A clock path through many larger cells (no signed paths in their
/// summaries) and level devices in turn settles in a few rounds, not one per
/// cell (the real-chip `64 rounds` report).
#[test]
fn big_cell_chain_settles_in_few_rounds() {
    let (full, h) = both("t_bigchain", &models_parse("").unwrap());
    assert_eq!(full, h);
    assert_eq!(full.len(), 1);
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/netlists/");
    let texts = vec![
        std::fs::read_to_string(format!("{dir}cells.cdl")).unwrap(),
        std::fs::read_to_string(format!("{dir}t_bigchain.cdl")).unwrap(),
    ];
    let lib = cdl::parse_all(&texts, &models_parse("").unwrap()).unwrap();
    let cfg = models_parse("").unwrap();
    let mut cache = CccCache::default();
    let hh = Hier::run(&lib, Some("TOP"), &cfg, &["CK".to_string()], &mut cache, &mut ConeState::default(), false, false).unwrap();
    assert_eq!(hh.stats.unconverged, 0);
    let rounds = hh.stats.slowest.iter().map(|s| s.6).max().unwrap();
    assert!(rounds <= 4, "{rounds} rounds");
}

/// A clock path mixing larger cells, TG / mux cells (expanded), gate cells,
/// inverters of the level and a divider cell, with two clocks: settles in a
/// couple of rounds and expansions (the real-chip `64 rounds, 10 flattens`).
#[test]
fn mixed_clock_path_settles() {
    let (full, h) = both_with("t_mixchain", &models_parse("").unwrap(), &["CK", "WCK"]);
    assert_eq!(full, h);
    assert!(full.len() >= 5, "{} latches", full.len());
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/netlists/");
    let texts = vec![
        std::fs::read_to_string(format!("{dir}cells.cdl")).unwrap(),
        std::fs::read_to_string(format!("{dir}t_mixchain.cdl")).unwrap(),
    ];
    let cfg = models_parse("").unwrap();
    let lib = cdl::parse_all(&texts, &cfg).unwrap();
    let mut cache = CccCache::default();
    let clocks = vec!["CK".to_string(), "WCK".to_string()];
    let hh = Hier::run(&lib, Some("TOP"), &cfg, &clocks, &mut cache, &mut ConeState::default(), false, false).unwrap();
    assert_eq!(hh.stats.unconverged, 0);
    let top = hh.stats.slowest.iter().find(|s| s.1 == "TOP").unwrap();
    assert!(top.5 <= 4 && top.6 <= 3, "{} flattens, {} rounds", top.5, top.6);
}

/// Oscillator cells muxed into a clock path: every oscillator's output stays a
/// clock when the TG after it is expanded (the expanded cell's output gate is
/// the driver there, not the TG), and the level settles.
#[test]
fn oscillator_cells_in_clock_path() {
    let (full, h) = both_with("t_oscmix", &models_parse("").unwrap(), &["CK", "WCK"]);
    assert!(full.len() >= 5, "{} latches", full.len());
    let missing: Vec<&String> = full.iter().filter(|l| !h.contains(l)).collect();
    let extra: Vec<&String> = h.iter().filter(|l| !full.contains(l)).collect();
    assert!(missing.is_empty() && extra.is_empty(), "missing {missing:#?}\nextra {extra:#?}");
}

/// A ripple counter of divider cells: every stage is a clock (flat used to
/// stop after 8 generations of dividers), the same in hier.
#[test]
fn ripple_counter_all_stages() {
    let (full, h) = both("t_ripple", &models_parse("").unwrap());
    assert_eq!(full, h);
    // 12 stage latches + the flops inside the divider cells
    assert!(full.iter().filter(|l| l.contains("\"storage\":[\"XL")).count() == 12, "{full:#?}");
}

/// A ripple counter written in the level (DFF children, the feedback inverter
/// here): every stage's flop is expanded in one step, not one expansion of the
/// whole level per stage (each stage's clock is reached through the storage of
/// the stage before).
#[test]
fn ripple_counter_in_level_expands_once() {
    let (full, h) = both("t_ripple_inline", &models_parse("").unwrap());
    assert_eq!(full, h);
    assert_eq!(full.iter().filter(|l| l.contains("\"storage\":[\"XL")).count(), 12, "{full:#?}");
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/netlists/");
    let texts =
        vec![std::fs::read_to_string(format!("{dir}cells.cdl")).unwrap(), std::fs::read_to_string(format!("{dir}t_ripple_inline.cdl")).unwrap()];
    let cfg = models_parse("").unwrap();
    let lib = cdl::parse_all(&texts, &cfg).unwrap();
    let mut cache = CccCache::default();
    let h = Hier::run(&lib, Some("TOP"), &cfg, &["CK".to_string()], &mut cache, &mut ConeState::default(), false, false).unwrap();
    let top = h.stats.slowest.iter().find(|x| x.1 == "TOP").unwrap();
    assert!(top.5 <= 3, "TOP flattened {} times", top.5);
}

/// Decoder-like children (every input to every output): grouped summary
/// edges give the same latches as a full flatten.
#[test]
fn decoder_children_grouped_edges() {
    let (full, h) = both("t_decoder", &models_parse("").unwrap());
    assert_eq!(full, h);
    assert_eq!(full.iter().filter(|l| l.contains("\"storage\":[\"XL")).count(), 4);
}

/// Strap-only (EM / metal option) cells and power clamps on the clock path:
/// a strap chain over an internal node, two independent straps in one cell,
/// a 2-input selector, and a clock buffer cell holding VDD-to-VSS clamp NMOS.
/// Regressions: the chain and the second strap were cut (only the lowest-Rt
/// strap of the cell was kept): latch missed / half its ctrl missing; `--hier`
/// read VDD as low in the clamp cell and the clock stopped there.
#[test]
fn straps_and_clamps_on_clock_path() {
    let (full, h) = both_with("t_kb_lessons", &models_parse("").unwrap(), &["CK1", "CK2", "CK3", "CK4"]);
    assert_eq!(full, h);
    assert_eq!(full.len(), 4, "{full:#?}");
    for (ck, a, b) in [("CK1", "a1", "a3"), ("CK2", "b1", "b1b"), ("CK3", "c1", "c3"), ("CK4", "d1", "d2")] {
        let l = full.iter().find(|l| l.contains(&format!("\"root\":\"{ck}\""))).unwrap_or_else(|| panic!("{ck}: {full:#?}"));
        assert!(l.contains("TransparentLatch"), "{l}");
        assert!(l.contains(&format!("\"net\":\"{a}\"")) && l.contains(&format!("\"net\":\"{b}\"")), "{ck}: {l}");
    }
    // the selector's unselected input stays apart from the clock
    assert!(!full.iter().any(|l| l.contains("STATIC")), "{full:#?}");
}

/// A net used as a MOS bulk that matches no supply rule (a ground named `GND`)
/// is warned: read as a signal, every gate on it loses its rail silently.
#[test]
fn bulk_net_outside_supply_rule_is_warned() {
    let text = ".SUBCKT INV2 A Y VDD GND\nMP Y A VDD VDD m0 W=2u L=0.1u\nMN Y A GND GND m0 W=1u L=0.1u\n.ENDS\n\
                .SUBCKT TOP A Y VDD GND\nX1 A B VDD GND INV2\nX2 B Y VDD GND INV2\n.ENDS\n";
    let lib = cdl::parse_all(&[text.to_string()], &models_parse("").unwrap()).unwrap();
    let w: Vec<&String> = lib.warnings.iter().filter(|w| w.contains("MOS bulk terminals")).collect();
    assert_eq!(w.len(), 1, "{:#?}", lib.warnings);
    assert!(w[0].contains("GND (2 in TOP)"), "{}", w[0]);
    let cfg = models_parse("supply = V.*|GND").unwrap();
    let lib = cdl::parse_all(&[text.to_string()], &cfg).unwrap();
    assert!(!lib.warnings.iter().any(|w| w.contains("MOS bulk terminals")), "{:#?}", lib.warnings);
}

/// A jam latch (write stack against a keeper): sizes are not used, so the
/// fight is X and its transparent phase unknown; still a latch of CK.
#[test]
fn jam_latch_without_sizes() {
    let (full, h) = both("t_inst_params", &models_parse("").unwrap());
    assert_eq!(full, h);
    assert_eq!(full.len(), 2, "{full:#?}");
    for l in &full {
        assert!(l.contains("\"class\":\"ClockedOther\"") && l.contains("\"root\":\"CK\""), "{l}");
    }
}

/// R2 on no bulk: VDD / VSS of back-biased cells (bulks on VPP / VBB) are high /
/// low from the MOS sources they feed (a supply-to-supply clamp gives no vote),
/// so the clock passes the buffers; `--hier` reads the same values per cell.
#[test]
fn rails_from_sources_without_bulk() {
    let (full, h) = both("t_src_rail", &models_parse("").unwrap());
    assert_eq!(full, h);
    assert_eq!(full.len(), 1, "{full:#?}");
    assert!(full[0].contains("\"class\":\"TransparentLatch\"") && full[0].contains("\"root\":\"CK\""), "{full:#?}");
}

/// A clock that stops itself (SR latch -> clock gate -> ripple counter -> the
/// last stage resets the SR latch): one odd loop with the clock inside. Each
/// counter flop's master and slave are found (held by their own clock, which
/// comes from the rest of the loop), and a flop clocked by a counter stage
/// (phase unknown, its clock and inverted clock held together).
#[test]
fn self_stopping_clock_counter() {
    let (full, h) = both("t_selfstop", &models_parse("").unwrap());
    assert_eq!(full, h);
    for s in ["XEL/n1", "XT0/XF/XM/n1", "XT0/XF/XS/n1", "XT1/XF/XM/n1", "XT1/XF/XS/n1", "XT2/XF/XM/n1", "XT2/XF/XS/n1", "XF9/XM/n1", "XF9/XS/n1"] {
        assert!(full.iter().any(|l| l.contains(&format!("\"storage\":[\"{s}\""))), "{s}: {full:#?}");
    }
}

/// A supply used only on gates (a receiver's tail bias) is unknown under R2
/// and stops the clock; a `rail_high` rule on its original name gives its
/// level, the same in flat and `--hier`. The cell's port name is not looked at.
#[test]
fn comparator_with_gate_only_reference() {
    // the reference input device is X (VREF: gate only, R2): the latch is
    // still found (R8), flagged unknown_rail; a rail rule removes the flag
    let rec = |rules: &str| {
        let (full, h) = both("t_vref_cmp", &models_parse(rules).unwrap());
        assert_eq!(full, h, "{rules}");
        full.into_iter().find(|l| l.contains("\"storage\":[\"CN\",\"CP\"]")).unwrap_or_default()
    };
    let x = rec("");
    assert!(x.contains("\"root\":\"CK\"") && x.contains("\"unknown_rail\""), "{x}");
    let r = rec("rail_high = VREF");
    assert!(r.contains("\"root\":\"CK\"") && !r.contains("unknown_rail"), "{r}");
}

#[test]
fn rail_rule_on_gate_only_supply() {
    let latch = |rules: &str| {
        let (full, h) = both("t_rail_rule", &models_parse(rules).unwrap());
        assert_eq!(full, h, "{rules}");
        full.iter().any(|l| l.contains("\"storage\":[\"XL/n1\"") && l.contains("\"root\":\"CK\""))
    };
    assert!(!latch(""));
    assert!(latch("rail_high = VB"));
    assert!(!latch("rail_high = VBIAS"));
    assert!(!latch("rail_high = VB\nrail_low = VB"));
}

/// Supplies of unknown level asked from the user: flat and `--hier` (full names).
fn rail_asks(case: &str, rules: &str) -> (Vec<String>, Vec<String>) {
    let cfg = models_parse(rules).unwrap();
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/netlists/");
    let texts = vec![
        std::fs::read_to_string(format!("{dir}cells.cdl")).unwrap(),
        std::fs::read_to_string(format!("{dir}{case}.cdl")).unwrap(),
    ];
    let clocks = vec!["CK".to_string()];
    let lib = cdl::parse_all(&texts, &cfg).unwrap();
    let ckt = Circuit::build(lib.flatten(Some("TOP"), &cfg).unwrap(), &cfg);
    // VBX (no clock, no latch) is of unknown level too: it is simply not asked
    assert!(ckt.unknown_rail_gates.iter().any(|&n| ckt.flat.name(n) == "VBX"));
    let rep = analyze(&ckt, &clocks).unwrap();
    let needs = latchfind::rails::rail_needs(&ckt, &rep, &latches::latches(&ckt, &rep, false));
    let flat = latchfind::rails::Asks::of_circuit(&ckt, &needs);
    let mut cache = CccCache::default();
    let h = Hier::run(&lib, Some("TOP"), &cfg, &clocks, &mut cache, &mut ConeState::default(), false, false).unwrap();
    let hier = h.rail_asks();
    let names = |a: &latchfind::rails::Asks| a.by_rail.iter().map(|(k, v)| format!("{k}:{}", v.1.name())).collect::<Vec<_>>();
    (names(&flat), names(&hier))
}

/// Only supplies of unknown level that a clock or latch result depends on are
/// asked: the clock receiver's tail (the clock stops there) and a clocked
/// comparator's reference (its latch), not a bias no clock reaches. A given
/// level removes the question; flat and `--hier` ask the same.
#[test]
fn rail_asked_only_where_a_result_depends_on_it() {
    let (f, h) = rail_asks("t_rail_ask", "");
    assert_eq!(f, ["VB:clock", "VREF:latch"]);
    assert_eq!(h, f);
    let (f, h) = rail_asks("t_rail_ask", "rail_high = VB");
    assert_eq!(f, ["VREF:latch"]);
    assert_eq!(h, f);
    let (f, h) = rail_asks("t_rail_ask", "rail_high = VB|VREF");
    assert!(f.is_empty() && h.is_empty(), "{f:?} {h:?}");
}

#[test]
fn multi_root_chain_settles_in_few_rounds() {
    // a clock of two roots through a chain of inverter cells: the stages'
    // clock `src` follows the chain inside one round (it used to move one
    // stage per round: 8 rounds for 8 stages, each a full re-analysis)
    let cfg = models_parse("").unwrap();
    let (full, hier) = both_with("t_multi_chain", &cfg, &["CK", "WCK"]);
    assert_eq!(full, hier);
    assert_eq!(hier.len(), 1, "the latch on the delayed clock: {hier:?}");
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/netlists/");
    let texts = vec![
        std::fs::read_to_string(format!("{dir}cells.cdl")).unwrap(),
        std::fs::read_to_string(format!("{dir}t_multi_chain.cdl")).unwrap(),
    ];
    let lib = cdl::parse_all(&texts, &cfg).unwrap();
    let mut cache = CccCache::default();
    let clocks = vec!["CK".to_string(), "WCK".to_string()];
    let h = Hier::run(&lib, Some("TOP"), &cfg, &clocks, &mut cache, &mut ConeState::default(), false, false).unwrap();
    let rounds = h.stats.slowest.iter().filter(|s| s.1 == "DLYC").map(|s| s.6).max().expect("DLYC analyzed");
    assert!(rounds <= 2, "DLYC took {rounds} rounds");
}

/// `--clock` given by instance path (a net inside one instance of a cell):
/// --hier opens the instances on the way and finds what the flat run finds.
#[test]
fn clock_net_inside_a_cell_by_path() {
    let (full, h) = both_with("t_subroot", &models_parse("").unwrap(), &["XB/XC/BUF_CK"]);
    assert_eq!(full, h);
    let st: Vec<&str> = full.iter().map(|l| l.split("\"storage\":[\"").nth(1).unwrap().split('"').next().unwrap()).collect();
    assert!(st.contains(&"XB/XC/XL/n1") && st.contains(&"XL1/n1"), "{full:#?}");
    assert!(!st.iter().any(|s| s.starts_with("XB/XD/") || s.starts_with("XL2/")), "{full:#?}");
}
