;; csaSite.example.il -- all per-site settings in one file.
;;
;; Copy this file outside the package (it is replaced on every update), fill
;; it in, and load the package from .cdsinit (or the CIW) with:
;;   csaSkillDir = "/path/to/mls-rhel8-x86_64/skill"
;;   csaSiteFile = "/path/to/my_csaSite.il"
;;   load(strcat(csaSkillDir "/csaInit.il"))
;; csaInit.il loads it right after csaConfig.il, so every value here wins.
;; Leave a line commented out to keep the default from csaConfig.il.

;; ---------------------------------------------------------------- binaries
;; nil: the directory above csaSkillDir when it holds the binaries (release
;; tarball), else PATH.
; csaBinDir = "/path/to/mls-rhel8-x86_64"

;; ---------------------------------------------------------------- design
; csaTopLib  = "LIB"
; csaTopCell = "TOP"
; csaTopView = "schematic"
; csaViews   = list("schematic" "cmos_sch")

;; ---------------------------------------------------------------- analysis
; csaRules    = "/path/to/rules.cfg"       ; supply / nmos / pmos / std_cell regexes
; csaClocks   = list("CK" "CKB")           ; TOP clock nets (or "CK_T:CK_C" pairs)
; csaExtraCdl = list("/path/to/cells.cdl")
; csaExtraArgs = ""

;; ---------------------------------------------------------------- CDL export
; csaSiCmd  = "si"
; csaCdsLib = "/path/to/cds.lib"           ; nil = cds.lib in the working directory
;; si stops with basic / nlpglobals not found: the site cds.lib lacks the
;; Cadence basic library. t = standard place in the Virtuoso install.
; csaBasicLib = t
; csaNetlistingMode = "Analog"             ; nil = leave CDS_Netlisting_Mode alone
; csaSiEnvExtra = list("preserveCAP = 't")

;; ---------------------------------------------------------------- runs, probes
; csaRunRoot = "/path/to/csa_runs"
; csaProbeFn = 'mySiteProbe
