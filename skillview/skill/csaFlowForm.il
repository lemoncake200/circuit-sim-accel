;; csaFlowForm.il -- one form for the whole flow (optional: every button runs
;; a CIW command of csaFlow.il / csaMargin.il that can be typed instead).
;;
;;   csaFlowForm()
;;
;;   A  Netlist      "Export CDL" (schematic lib/cell/view -> CDL, background)
;;                   or type existing CDL file(s) in "CDL file(s)"
;;   B  Analysis     top, TOP clocks, rules, options -> "Run analysis" (background;
;;                   progress in the status line and the CIW), "Stop", "Log"
;;   C  Result       margin file (filled in after a run) -> "Load", filter,
;;                   row list, "Show in schematic"
;;   D  Probes       "Probe selected" / "Probe all shown" call csaProbeFn
;;
;; VERIFICATION STATUS (target: Virtuoso IC23.1, not run there yet):
;; hiCreateStringField (?editable), hiCreateCyclicField, hiCreateBooleanButton,
;; hiCreateListBoxField (?multipleSelect, ?callback), hiGetListBoxValue,
;; hiCreateButton, hiCreateAppForm (?buttonLayout 'Close), hiDisplayForm,
;; and setting form->field->value / ->choices: [unverified in IC23.1].
;; Check them in the "Cadence User Interface SKILL Reference" (cdnshelp).

csaFlowFormObj = nil

procedure(csaFFv(name)
  ;; value of a form field (string fields: trimmed, "" -> nil)
  let((v)
    v = get(get(csaFlowFormObj name) 'value)
    when(stringp(v)
      v = buildString(parseString(v " \t") " ")
      when(equal(v "") v = nil))
    v))

procedure(csaFFset(name value)
  when(csaFlowFormObj errset(putprop(get(csaFlowFormObj name) value 'value)))
  value)

procedure(csaFFStatus(msg)
  csaFFset('status msg))

procedure(csaFFExport()
  csaFFStatus("cdl: starting")
  errset(csaExportCdl(csaFFv('lib) csaFFv('cell) csaFFv('view)) t))

procedure(csaFFRun()
  ;; form values override csaConfig.il for this run only
  let((cdl rules extra hier backend)
    cdl = when(csaFFv('cdl) parseString(csaFFv('cdl) " "))
    rules = csaRules  extra = csaExtraArgs  hier = csaHier  backend = csaBackend
    csaRules = csaFFv('rules)
    csaExtraArgs = or(csaFFv('extra) "")
    csaHier = csaFFv('hier)
    csaBackend = csaFFv('backend)
    errset(csaRunAnalysis(cdl csaFFv('top) csaFFv('clocks)) t)
    csaRules = rules  csaExtraArgs = extra  csaHier = hier  csaBackend = backend
    t))

procedure(csaFFLoad()
  let((f)
    f = csaFFv('margins)
    if(f then errset(csaMarginLoad(f) t) else csaFFStatus("give a margin file (margins.tsv)"))))

procedure(csaFFFilter()
  csaMarginSetFilter(csaFFv('filter))
  csaFFRows())

procedure(csaFFRows()
  ;; refill the row list (at most csaMarginListMax rows)
  let((labels k n)
    k = 0
    n = length(csaMShown)
    foreach(r csaMShown
      when(k < csaMarginListMax labels = cons(csaMarginLabel(r) labels))
      k = k + 1)
    when(csaFlowFormObj
      errset(putprop(get(csaFlowFormObj 'rows) reverse(labels) 'choices))
      when(csaMFile csaFFset('margins csaMFile)))
    csaFFStatus(sprintf(nil "%d of %d rows%s%s" n length(csaMRows)
                        if(csaMFilter sprintf(nil " match %L" csaMFilter) "")
                        if(n > csaMarginListMax sprintf(nil ", first %d listed" csaMarginListMax) "")))
    n))

procedure(csaFFSelected()
  ;; rows selected in the list (each label starts with the row id)
  let((sel)
    sel = car(errset(if(isCallable('hiGetListBoxValue)
                       hiGetListBoxValue(get(csaFlowFormObj 'rows))
                       get(get(csaFlowFormObj 'rows) 'value))))
    when(stringp(sel) sel = list(sel))
    setof(r mapcar(lambda((s) csaMarginRow(atoi(car(parseString(s " "))))) sel) r)))

procedure(csaFFShow()
  let((rows)
    rows = csaFFSelected()
    if(rows then errset(csaMarginShow(car(rows)) t) else csaFFStatus("select a row first"))))

procedure(csaFFProbeSel()
  let((rows)
    rows = csaFFSelected()
    if(rows then errset(csaProbe(rows) t) else csaFFStatus("select rows first"))))

procedure(csaFFProbeAll()
  errset(csaProbe(csaMShown) t))

procedure(csaFlowForm()
  let((cv fields)
    cv = csaCurrentCv()
    fields = list(
      ;; A
      hiCreateStringField(?name 'lib ?prompt "A. Lib" ?value if(cv cv~>libName ""))
      hiCreateStringField(?name 'cell ?prompt "   Cell" ?value if(cv cv~>cellName ""))
      hiCreateStringField(?name 'view ?prompt "   View" ?value if(cv cv~>viewName "schematic"))
      hiCreateButton(?name 'export ?buttonText "A. Export CDL (background)" ?callback "csaFFExport()")
      hiCreateStringField(?name 'cdl ?prompt "   CDL file(s)" ?value or(csaFlowCdl ""))
      ;; B
      hiCreateStringField(?name 'top ?prompt "B. Top subckt"
        ?value or(csaFlowCdlTop csaTopCell when(cv cv~>cellName) ""))
      hiCreateStringField(?name 'clocks ?prompt "   TOP clocks" ?value buildString(or(csaClocks nil) " "))
      hiCreateStringField(?name 'rules ?prompt "   Rules file" ?value or(csaRules ""))
      hiCreateStringField(?name 'extra ?prompt "   Extra options" ?value or(csaExtraArgs ""))
      hiCreateCyclicField(?name 'backend ?prompt "   Backend"
        ?choices list("pulsefind" "latchfind") ?value csaBackend)
      hiCreateBooleanButton(?name 'hier ?buttonText "--hier (full chip)" ?value csaHier)
      hiCreateButton(?name 'run ?buttonText "B. Run analysis (background)" ?callback "csaFFRun()")
      hiCreateButton(?name 'stop ?buttonText "Stop" ?callback "csaFlowStop()")
      hiCreateButton(?name 'log ?buttonText "Log" ?callback "csaFlowLog()")
      hiCreateStringField(?name 'status ?prompt "Status" ?value "idle" ?editable nil)
      ;; C
      hiCreateStringField(?name 'margins ?prompt "C. Margin file" ?value or(csaMFile ""))
      hiCreateButton(?name 'load ?buttonText "C. Load" ?callback "csaFFLoad()")
      hiCreateStringField(?name 'filter ?prompt "   Filter (regex)" ?value or(csaMFilter "")
        ?callback "csaFFFilter()")
      hiCreateButton(?name 'apply ?buttonText "Apply filter" ?callback "csaFFFilter()")
      hiCreateListBoxField(?name 'rows ?prompt "   Rows" ?choices nil ?numRows 14
        ?multipleSelect t ?callback "csaFFShow()")
      hiCreateButton(?name 'show ?buttonText "Show in schematic" ?callback "csaFFShow()")
      hiCreateButton(?name 'clear ?buttonText "Clear highlight" ?callback "csaClear()")
      ;; D
      hiCreateButton(?name 'probeSel ?buttonText "D. Probe selected rows" ?callback "csaFFProbeSel()")
      hiCreateButton(?name 'probeAll ?buttonText "D. Probe all shown rows" ?callback "csaFFProbeAll()"))
    csaFlowFormObj = hiCreateAppForm(?name 'csaFlowFormObj ?formTitle "Latch margin points: netlist / analysis / probes"
                                     ?fields fields ?buttonLayout 'Close)
    csaFlowStatusFn = 'csaFFStatus
    when(csaMRows csaFFRows())
    hiDisplayForm(csaFlowFormObj)
    csaFlowFormObj))
