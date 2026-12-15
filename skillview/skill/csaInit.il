;; csaInit.il -- load the review package.
;;
;; In the CIW or .cdsinit:
;;   csaSkillDir = "/path/to/circuit-sim-accel/skillview/skill"
;;   csaSiteFile = "/path/to/my_csaSite.il"    ; optional, see csaSite.example.il
;;   load(strcat(csaSkillDir "/csaInit.il"))
;; Site settings: copy csaSite.example.il, fill it in and name it in
;; csaSiteFile (it is loaded right after csaConfig.il), or edit csaConfig.il.

unless(boundp('csaSkillDir) && csaSkillDir
  error("csaInit.il: set csaSkillDir to the skillview/skill directory first\n"))
load(strcat(csaSkillDir "/csaConfig.il"))
when(boundp('csaSiteFile) && csaSiteFile
  if(isFile(csaSiteFile)
    then load(csaSiteFile) printf("csa: site settings %s\n" csaSiteFile)
    else error("csaInit.il: csaSiteFile %s not found\n" csaSiteFile)))
;; release tarball: the binaries sit next to the skill directory
unless(csaBinDir
  when(isFile(strcat(csaSkillDir "/../" csaBackend))
    csaBinDir = strcat(csaSkillDir "/..")
    printf("csa: binaries in %s\n" csaBinDir)))
load(strcat(csaSkillDir "/csaReview.il"))
load(strcat(csaSkillDir "/csaForm.il"))
load(strcat(csaSkillDir "/csaFlow.il"))
load(strcat(csaSkillDir "/csaMargin.il"))
load(strcat(csaSkillDir "/csaFlowForm.il"))
printf("csa review package loaded. csaLoad(\"review.tsv\") then csaNext() or csaForm()\n")
printf("csa flow: csaFlowForm(), or csaExportCdl() / csaRunAnalysis() / csaMarginLoad() / csaProbe()\n")
