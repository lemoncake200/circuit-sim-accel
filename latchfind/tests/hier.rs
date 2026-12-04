//! `--hier` (per-master analysis, reused per instance) must give the same latch
//! list as a full flatten.
use latchfind::{analysis::analyze, cache::CccCache, cdl, circuit::Circuit, cone::ConeState, config::Config, hier::Hier, latches};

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
        "t_jam_cells", "t_ls_clock",
    ] {
        let (full, h) = both(case, &Config::default());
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
    let (full, h) = both("t_jam_cells", &Config::default());
    assert_eq!(full, h);
    assert_eq!(full.len(), 6, "{full:#?}");
}

/// A level shifter on a clock path (in / inb carry the clock and its complement,
/// inline, as its own cell, behind a clock gate) passes the clock: it holds no
/// state under the clock. Regression: it was storage and the clock stopped there.
#[test]
fn level_shifter_passes_clock() {
    let (full, h) = both("t_ls_clock", &Config::default());
    assert_eq!(full, h);
    assert_eq!(full.len(), 3, "{full:#?}");
    assert!(full.iter().all(|l| l.contains("\"class\":\"TransparentLatch\",\"root\":\"CK\"")), "{full:#?}");
}

/// A latch whose one ctrl net carries two roots (a CK / WCK mux selected by data):
/// no single root conditions it. Regression (full-chip `--hier` run): the latch
/// writers and the report indexed `rep.roots` with `MULTI` (usize::MAX) and panicked.
#[test]
fn latch_on_multi_root_ctrl() {
    let (full, h) = both_with("t_multi", &Config::default(), &["CK", "WCK"]);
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
    let (full, h) = both("t_hier_deep", &Config::default());
    assert_eq!(full, h);
    assert!(!full.is_empty());
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/netlists/");
    let texts = vec![
        std::fs::read_to_string(format!("{dir}cells.cdl")).unwrap(),
        std::fs::read_to_string(format!("{dir}t_hier_deep.cdl")).unwrap(),
    ];
    let lib = cdl::parse_all(&texts, &Config::default()).unwrap();
    let cfg = Config::default();
    let flat = lib.flatten(Some("TOP"), &cfg).unwrap();
    let mut cache = CccCache::default();
    let hh = Hier::run(&lib, Some("TOP"), &cfg, &["CK".to_string()], &mut cache, &mut ConeState::default(), false, false).unwrap();
    assert!(hh.stats.max_devices * 10 < flat.devices.len(), "{:?} vs {} flat devices", hh.stats, flat.devices.len());
}

#[test]
fn hier_reaches_pll_clock_with_open_rule() {
    let cfg = Config::parse("open = PLL\n").unwrap();
    let (full, h) = both("t_pll_sub", &cfg);
    assert_eq!(full, h);
    assert!(h.iter().any(|l| l.contains("OSC")), "{h:?}");
}

/// No `open` rule: the PLL's VCO (current-starved stages that cannot orient
/// their devices alone) is found from the rails its parent knows.
#[test]
fn hier_reaches_pll_clock_without_name_rule() {
    let (full, h) = both("t_pll_sub", &Config::default());
    assert_eq!(full, h);
    assert!(h.iter().any(|l| l.contains("OSC")), "{h:?}");
}

/// A ring no clock reaches is listed (flat and --hier), not used as a root.
#[test]
fn free_oscillator_is_listed() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/netlists/");
    let texts = vec![
        std::fs::read_to_string(format!("{dir}cells.cdl")).unwrap(),
        std::fs::read_to_string(format!("{dir}t_pll.cdl")).unwrap(),
    ];
    let cfg = Config::default();
    let clocks = vec!["CK".to_string()];
    let lib = cdl::parse_all(&texts, &Config::default()).unwrap();
    let ckt = Circuit::build(lib.flatten(Some("TOP"), &cfg).unwrap(), &cfg);
    let rep = analyze(&ckt, &clocks).unwrap();
    let flat: Vec<Vec<String>> =
        rep.free_oscillators().iter().map(|l| l.iter().map(|&n| ckt.flat.name(n).to_string()).collect()).collect();
    assert_eq!(flat.len(), 1, "{flat:?}");
    let mut cache = CccCache::default();
    let h = Hier::run(&lib, Some("TOP"), &cfg, &clocks, &mut cache, &mut ConeState::default(), false, false).unwrap();
    let hl = h.free_oscillators_all();
    assert_eq!(hl.len(), 1, "{hl:?}");
    let (mut a, mut b) = (flat[0].clone(), hl[0].1.clone());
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
    let cfg = Config::parse("supply = V.*\nnmos = nch.*\npmos = pch.*\n").unwrap();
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
    let (full, h) = both("t_bigchain", &Config::default());
    assert_eq!(full, h);
    assert_eq!(full.len(), 1);
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/netlists/");
    let texts = vec![
        std::fs::read_to_string(format!("{dir}cells.cdl")).unwrap(),
        std::fs::read_to_string(format!("{dir}t_bigchain.cdl")).unwrap(),
    ];
    let lib = cdl::parse_all(&texts, &Config::default()).unwrap();
    let cfg = Config::default();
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
    let (full, h) = both_with("t_mixchain", &Config::default(), &["CK", "WCK"]);
    assert_eq!(full, h);
    assert!(full.len() >= 5, "{} latches", full.len());
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/netlists/");
    let texts = vec![
        std::fs::read_to_string(format!("{dir}cells.cdl")).unwrap(),
        std::fs::read_to_string(format!("{dir}t_mixchain.cdl")).unwrap(),
    ];
    let cfg = Config::default();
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
    let (full, h) = both_with("t_oscmix", &Config::default(), &["CK", "WCK"]);
    assert!(full.len() >= 5, "{} latches", full.len());
    let missing: Vec<&String> = full.iter().filter(|l| !h.contains(l)).collect();
    let extra: Vec<&String> = h.iter().filter(|l| !full.contains(l)).collect();
    assert!(missing.is_empty() && extra.is_empty(), "missing {missing:#?}\nextra {extra:#?}");
}

/// A ripple counter of divider cells: every stage is a clock (flat used to
/// stop after 8 generations of dividers), the same in hier.
#[test]
fn ripple_counter_all_stages() {
    let (full, h) = both("t_ripple", &Config::default());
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
    let (full, h) = both("t_ripple_inline", &Config::default());
    assert_eq!(full, h);
    assert_eq!(full.iter().filter(|l| l.contains("\"storage\":[\"XL")).count(), 12, "{full:#?}");
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/netlists/");
    let texts =
        vec![std::fs::read_to_string(format!("{dir}cells.cdl")).unwrap(), std::fs::read_to_string(format!("{dir}t_ripple_inline.cdl")).unwrap()];
    let cfg = Config::default();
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
    let (full, h) = both("t_decoder", &Config::default());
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
    let (full, h) = both_with("t_kb_lessons", &Config::default(), &["CK1", "CK2", "CK3", "CK4"]);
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
    let lib = cdl::parse_all(&[text.to_string()], &Config::default()).unwrap();
    let w: Vec<&String> = lib.warnings.iter().filter(|w| w.contains("MOS bulk terminals")).collect();
    assert_eq!(w.len(), 1, "{:#?}", lib.warnings);
    assert!(w[0].contains("GND (2 in TOP)"), "{}", w[0]);
    let cfg = Config::parse("supply = V.*|GND").unwrap();
    let lib = cdl::parse_all(&[text.to_string()], &cfg).unwrap();
    assert!(!lib.warnings.iter().any(|w| w.contains("MOS bulk terminals")), "{:#?}", lib.warnings);
}

/// Gates sized by instance parameters (a jam latch whose keeper is weak only
/// through `WN=` / `WP=` on its INV instances, also passed down from the
/// parent's own parameter). Regression: instance values were not applied, the
/// keeper had the master's default (strong) size, and the latch came out as
/// `ClockedOther` with no root and no phase.
#[test]
fn instance_parameters_size_the_keeper() {
    let (full, h) = both("t_inst_params", &Config::default());
    assert_eq!(full, h);
    assert_eq!(full.len(), 2, "{full:#?}");
    for l in &full {
        assert!(l.contains("\"class\":\"TransparentLatch\",\"root\":\"CK\",\"transparent_when\":1"), "{l}");
    }
}

/// A clock through two transmission gates in series whose middle node is named
/// like a supply (`VCKM`, inline and inside a cell). Regression: read as a
/// supply, it cut the clock path and both latches were missed.
#[test]
fn supply_named_pass_node_keeps_clock() {
    let (full, h) = both_with("t_vpass", &Config::default(), &["CK"]);
    assert_eq!(full, h);
    assert_eq!(full.len(), 2, "{full:#?}");
    for l in &full {
        assert!(l.contains("\"class\":\"TransparentLatch\",\"root\":\"CK\""), "{l}");
    }
}
