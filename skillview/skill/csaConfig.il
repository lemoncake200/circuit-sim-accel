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
