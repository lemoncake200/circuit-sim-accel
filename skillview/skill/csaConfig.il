;; csaConfig.il -- site settings for the skillview review package.
;;
;; Everything that depends on the design environment lives here: library /
;; view names, how CDL names map to schematic names, highlight colors.
;; Edit this file (or override the variables in .cdsinit after loading it);
;; csaReview.il itself should not need changes.
;;
;; All names below are plain global variables so they are easy to override.

;; ---------------------------------------------------------------- top cell
;; Schematic that corresponds to the CDL --top subckt.
;; nil = use the cellview in the current window when csaLoad() is called.
csaTopLib  = nil          ; e.g. "MYCHIP_TOP"
csaTopCell = nil          ; e.g. "TOP"
csaTopView = "schematic"

;; Views tried, in order, when descending into an instance's master.
;; (Some sites use "cmos_sch" or "schematic_ana" for transistor-level views.)
csaViews = list("schematic" "cmos_sch")

;; --------------------------------------------------------- name mapping
;; CDL netlisters (auCdl, si) add a prefix to instance names: schematic I0 ->
;; CDL XI0, M0 -> MM0, R0 -> RR0 ... An instance name from the review file is
;; tried exactly first, then with its first character removed if that
;; character is in this list.
csaInstPrefixes = list("X" "M" "R" "C" "D" "Q")

;; Optional hooks for anything else (renamed nets, bus syntax, escaped names).
;; Set to a symbol of a procedure taking the CDL name and returning a list of
;; extra candidate names to try, e.g.
;;   procedure(mySiteNetNames(n) list(buildString(parseString(n "<>") "_")))
;;   csaNetNameFn = 'mySiteNetNames
csaNetNameFn  = nil
csaInstNameFn = nil

;; Bus bit syntax in the schematic. CDL uses A<3>; if the schematic shows A[3]
;; set this to t and both spellings are tried.
csaTryBrackets = t

;; ------------------------------------------------------------- display
;; Highlight layer-purpose pair per role. The y0..y9 "drawing" layers are the
;; usual highlight layers in Cadence technology libraries; replace them with
;; whatever your techlib provides.
csaRoleLayers = list(
  list("storage" list("y0" "drawing"))   ; latch storage nets
  list("dev"     list("y1" "drawing"))   ; transistors / instances of the latch core
  list("ctrl"    list("y2" "drawing"))   ; clock / control nets of a latch
  list("data"    list("y3" "drawing"))   ; data inputs
  list("out"     list("y4" "drawing"))   ; outputs
  list("clk"     list("y2" "drawing"))   ; clock tree, same phase as the root
  list("clkb"    list("y5" "drawing"))   ; clock tree, inverted phase
  list("clk?"    list("y6" "drawing"))   ; clock-like, phase unknown (e.g. mux select)
  list("dyn"     list("y7" "drawing"))   ; dynamic / precharged / tri-state clock node
  list("pulse"   list("y8" "drawing"))   ; pulse generator output
  list("stem"    list("y6" "drawing"))   ; the clock the pulse is made from
  list("finding" list("y9" "drawing"))   ; other pulsefind findings
)
csaDefaultLayer = list("y9" "drawing")

;; Zoom to the highlighted objects after showing an item.
csaZoom = t

;; t  = open each cell in a new window
;; nil = reuse one review window
csaNewWindow = nil

;; Print every highlighted object in the CIW (can be long for clock trees).
csaVerbose = nil

;; ====================================================================
;; Analysis flow: CDL export -> pulsefind -> margin points -> probes
;; (csaFlow.il, csaMargin.il, csaFlowForm.il; see ../README.md)
;; ====================================================================

;; ------------------------------------------------------------ binaries
;; Directory holding pulsefind, latchfind and skillview (the release tarball
;; directory). nil = find them on PATH.
csaBinDir = nil           ; e.g. "/tools/mls/mls-rhel8-x86_64"
;; Shell used to run csaRun.sh / csaCdlOut.sh.
csaShell = "/bin/sh"
;; Directory for run directories (one per run: run_<time>). nil = csa_runs
;; under Virtuoso's working directory.
csaRunRoot = nil

;; ------------------------------------------------------------ analysis (B)
;; "pulsefind" (latches on clock tree AND pulses) or "latchfind" (clock tree only)
csaBackend = "pulsefind"
;; t = --hier (each subckt analyzed once per clock context: full chip)
csaHier = t
;; Rules file (--config): supply / nmos / pmos / std_cell regexes. nil = none.
csaRules = nil            ; e.g. "/proj/x/rules.cfg"
;; TOP clock nets of the top subckt (--clock), e.g. list("CK" "CKB")
csaClocks = nil
;; Extra CDL files read before the netlist (cell libraries, model subckts).
csaExtraCdl = nil         ; e.g. list("/proj/x/stdcells.cdl")
;; Extra command-line options for the backend, e.g. "--allow-undefined"
csaExtraArgs = ""
;; t = also write review.tsv (skillview -o, highlights for csaLoad). It
;; flattens the whole netlist: leave nil for a full chip.
csaWriteReview = nil

;; ------------------------------------------------------------ CDL export (A)
;; Default: the si batch netlister with an si.env written from the values
;; below (csaCdlOut.sh). [unverified in IC23.1] Compare with the si.env that
;; File > Export > CDL writes on your installation and adjust.
csaSiCmd = "si"           ; command (may include a path / wrapper)
csaCdsLib = nil           ; nil = cds.lib in Virtuoso's working directory
;; Cadence `basic` library (si needs basic / nlpglobals). When the site
;; cds.lib chain does not define it, batch si stops ("basic" / "nlpglobals"
;; not found). Then set t (the standard place under the Virtuoso install,
;; found from `cds_root virtuoso` or $CDSHOME) or the library path: si gets a
;; wrapper cds.lib in the run directory (INCLUDE the site cds.lib, then
;; DEFINE basic). nil = use the site cds.lib as is.
csaBasicLib = nil         ; nil | t | "/path/to/basic"
;; CDS_Netlisting_Mode for the si run when the environment does not set it
;; (CDL netlisting expects "Analog"). nil = leave the environment as it is.
csaNetlistingMode = "Analog"
csaSiViewList = list("auCdl" "schematic")
csaSiStopList = list("auCdl")
;; Extra si.env lines, written as is (site CDL options), e.g.
;;   list("preserveCAP = 't" "globalPowerSig = \"\"")
csaSiEnvExtra = nil
;; A site that netlists another way: a procedure returning the shell command
;; that writes the CDL, called as (lib cell view outFile runDir), e.g.
;;   procedure(mySiteCdl(lib cell view out dir)
;;     sprintf(nil "my_cdl_out -lib %s -cell %s -view %s -o %s" lib cell view out))
;;   csaCdlCommandFn = 'mySiteCdl
csaCdlCommandFn = nil

;; ------------------------------------------------------------ result / probes (C, D)
;; Most rows shown in the form list (the rest are still in csaMarginRows()).
csaMarginListMax = 3000
;; Probe step: a procedure called with the list of selected margin rows
;; (each row: see csaMargin.il). The default only writes probe_points.tsv;
;; set your own probe-creation procedure here.
csaProbeFn = 'csaProbeStub
