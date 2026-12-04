;; csaInit.il -- load the review package.
;;
;; In the CIW or .cdsinit:
;;   csaSkillDir = "/path/to/circuit-sim-accel/skillview/skill"
;;   load(strcat(csaSkillDir "/csaInit.il"))
;; Site overrides: load your own settings file after this one, or edit csaConfig.il.

unless(boundp('csaSkillDir) && csaSkillDir
  error("csaInit.il: set csaSkillDir to the skillview/skill directory first\n"))
load(strcat(csaSkillDir "/csaConfig.il"))
load(strcat(csaSkillDir "/csaReview.il"))
load(strcat(csaSkillDir "/csaForm.il"))
load(strcat(csaSkillDir "/csaFlow.il"))
load(strcat(csaSkillDir "/csaMargin.il"))
load(strcat(csaSkillDir "/csaFlowForm.il"))
printf("csa review package loaded. csaLoad(\"review.tsv\") then csaNext() or csaForm()\n")
printf("csa flow: csaFlowForm(), or csaExportCdl() / csaRunAnalysis() / csaMarginLoad() / csaProbe()\n")
