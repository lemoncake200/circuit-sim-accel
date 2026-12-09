;; csaForm.il -- a small review form on top of csaReview.il (optional).
;;
;;   csaForm()        open the form; choose the top and the review file there
;;
;; Top Lib / Cell / View: the schematic that matches the CDL --top subckt
;; (defaults: csaTopLib / csaTopCell / csaTopView). An empty Cell keeps the
;; old behaviour: the top cellview of the current window.
;; Load: sets csaTopLib / csaTopCell / csaTopView from the fields, opens the
;; top, clears the highlights and every state of the previous top, reads the
;; review file (csaLoad) and refreshes the item list.
;;
;; The CIW commands in csaReview.il do everything the form does; use them if
;; this form does not come up on your Virtuoso version.
;;
;; VERIFICATION STATUS (target: Virtuoso IC23.1, not run there yet):
;; - hiCreateListBoxField ?callback and hiGetListBoxValue: as in Cadence forum
;;   examples (IC6.1.x). The earlier ?changeCB / ?doubleClickCB keywords were
;;   wrong and are no longer used.
;; - hiCreateCyclicField ?callback, hiCreateBooleanButton ?callback,
;;   hiCreateButton, hiCreateStringField ?editable, hiCreateAppForm
;;   ?buttonLayout 'Close, hiDisplayForm, field->value assignment:
;;   [unverified in IC23.1]. Check them in the "Cadence User Interface SKILL
;;   Reference" of your installation (cdnshelp).

procedure(csaFormKindCB(field form)
  let((v)
    v = field->value
    csaSetFilter(if(equal(v "all") nil v) csaFilterTagged)
    csaFormRefresh()))

procedure(csaFormTaggedCB(field form)
  csaSetFilter(csaFilterKind field->value)
  csaFormRefresh())

procedure(csaFormInfo()
  ;; what is loaded now: actual top, the review file's netlist top, item count
  sprintf(nil "top %s | netlist top %s | %d items%s" csaTopLabel() or(csaTopName "-") csaCount
          if(and(csaTopCv csaTopName !equal(upperCase(csaTopCv~>cellName) upperCase(csaTopName)))
            "  << TOP MISMATCH" "")))

procedure(csaFormRefresh()
  when(boundp('csaReviewForm) && csaReviewForm
    errset(csaReviewForm->items->choices = csaItemLabels())
    errset(csaReviewForm->info->value = csaFormInfo())))

procedure(csaFormPick(@rest args)
  ;; the selected label starts with the item index
  let((sel)
    sel = car(if(isCallable('hiGetListBoxValue)
                 hiGetListBoxValue(csaReviewForm->items)
                 csaReviewForm->items->value))
    when(sel csaShow(atoi(car(parseString(sel " ")))))))

procedure(csaFormText(field)
  ;; string field value without surrounding blanks; nil when empty
  let((v)
    v = car(errset(get(csaReviewForm field)->value))
    when(stringp(v) car(parseString(v " \t")))))

procedure(csaFormLoad()
  prog((lib cell view file n k)
    lib = csaFormText('topLib)
    cell = csaFormText('topCell)
    view = csaFormText('topView)
    file = csaFormText('file)
    unless(file return(csaAlert("give a review file")))
    when(and(cell !lib) return(csaAlert("Top Cell is set but Top Lib is empty")))
    csaTopLib = lib
    csaTopCell = cell
    csaTopView = or(view "schematic")
    csaFormStatus("loading ...")
    k = csaAlertCount
    n = csaLoad(file)
    csaFormRefresh()
    ;; keep an alert from csaLoad (top not opened, top mismatch) on the status line
    when(and(n csaAlertCount == k)
      csaFormStatus(sprintf(nil "loaded %d items" n)))
    return(n)))

procedure(csaForm()
  let((fields)
    fields = list(
      hiCreateStringField(?name 'topLib ?prompt "Top Lib" ?value or(csaTopLib ""))
      hiCreateStringField(?name 'topCell ?prompt "Top Cell (empty = current window)" ?value or(csaTopCell ""))
      hiCreateStringField(?name 'topView ?prompt "Top View" ?value or(csaTopView "schematic"))
      hiCreateStringField(?name 'file ?prompt "Review file" ?value or(csaReviewFile "review.tsv"))
      hiCreateButton(?name 'load ?buttonText "Load" ?callback "csaFormLoad()")
      hiCreateStringField(?name 'info ?prompt "Loaded" ?value csaFormInfo() ?editable nil)
      hiCreateStringField(?name 'status ?prompt "Status" ?value "" ?editable nil)
      hiCreateCyclicField(?name 'kind ?prompt "Kind"
        ?choices list("all" "latch" "clock" "pulse" "finding") ?value "all"
        ?callback "csaFormKindCB(hiGetCurrentForm()->kind hiGetCurrentForm())")
      hiCreateBooleanButton(?name 'tagged ?buttonText "Only items with review tags"
        ?value nil
        ?callback "csaFormTaggedCB(hiGetCurrentForm()->tagged hiGetCurrentForm())")
      hiCreateListBoxField(?name 'items ?prompt "Items" ?choices csaItemLabels()
        ?numRows 20 ?callback "csaFormPick()")
      hiCreateButton(?name 'prev ?buttonText "< Prev item" ?callback "csaPrev()")
      hiCreateButton(?name 'next ?buttonText "Next item >" ?callback "csaNext()")
      hiCreateButton(?name 'pcell ?buttonText "< Prev cell" ?callback "csaPrevCell()")
      hiCreateButton(?name 'ncell ?buttonText "Next cell >" ?callback "csaNextCell()")
      hiCreateButton(?name 'clear ?buttonText "Clear highlight" ?callback "csaClear()"))
    csaReviewForm = hiCreateAppForm(?name 'csaReviewForm ?formTitle "Latch / clock review"
                                    ?fields fields ?buttonLayout 'Close)
    hiDisplayForm(csaReviewForm)))
