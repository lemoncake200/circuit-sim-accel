;; csaForm.il -- a small review form on top of csaReview.il (optional).
;;
;;   csaForm()        open the form (after csaLoad)
;;
;; The CIW commands in csaReview.il do everything the form does; use them if
;; this form does not come up on your Virtuoso version.
;;
;; VERIFICATION STATUS: [unverified] all hi* form calls here (hiCreateListBoxField
;; keyword names ?changeCB / ?doubleClickCB, hiCreateButton, hiCreateCyclicField,
;; hiCreateAppForm ?buttonLayout, hiDisplayForm). Check them against the local
;; "Cadence User Interface SKILL Reference" and fix the keyword names if needed.

procedure(csaFormKindCB(field form)
  let((v)
    v = field->value
    csaSetFilter(if(equal(v "all") nil v) csaFilterTagged)
    csaFormRefresh()))

procedure(csaFormTaggedCB(field form)
  csaSetFilter(csaFilterKind field->value)
  csaFormRefresh())

procedure(csaFormRefresh()
  when(boundp('csaReviewForm) && csaReviewForm
    csaReviewForm->items->choices = csaItemLabels()))

procedure(csaFormPick(@rest args)
  ;; the selected label starts with the item index
  let((sel)
    sel = car(csaReviewForm->items->value)
    when(sel csaShow(atoi(car(parseString(sel " ")))))))

procedure(csaForm()
  let((fields)
    fields = list(
      hiCreateCyclicField(?name 'kind ?prompt "Kind"
        ?choices list("all" "latch" "clock" "pulse" "finding") ?value "all"
        ?callback "csaFormKindCB(hiGetCurrentForm()->kind hiGetCurrentForm())")
      hiCreateBooleanButton(?name 'tagged ?buttonText "Only items with review tags"
        ?value nil
        ?callback "csaFormTaggedCB(hiGetCurrentForm()->tagged hiGetCurrentForm())")
      hiCreateListBoxField(?name 'items ?prompt "Items" ?choices csaItemLabels()
        ?numRows 20 ?changeCB "csaFormPick()" ?doubleClickCB "csaFormPick()")
      hiCreateButton(?name 'prev ?buttonText "< Prev item" ?callback "csaPrev()")
      hiCreateButton(?name 'next ?buttonText "Next item >" ?callback "csaNext()")
      hiCreateButton(?name 'pcell ?buttonText "< Prev cell" ?callback "csaPrevCell()")
      hiCreateButton(?name 'ncell ?buttonText "Next cell >" ?callback "csaNextCell()")
      hiCreateButton(?name 'clear ?buttonText "Clear highlight" ?callback "csaClear()"))
    csaReviewForm = hiCreateAppForm(?name 'csaReviewForm ?formTitle "Latch / clock review"
                                    ?fields fields ?buttonLayout 'Close)
    hiDisplayForm(csaReviewForm)))
