;; csaForm.il -- a small review form on top of csaReview.il (optional).
;;
;;   csaForm()        open the form (after csaLoad)
;;
;; The CIW commands in csaReview.il do everything the form does; use them if
;; this form does not come up on your Virtuoso version.
;;
;; VERIFICATION STATUS (target: Virtuoso IC23.1, not run there yet):
;; - hiCreateListBoxField ?callback and hiGetListBoxValue: as in Cadence forum
;;   examples (IC6.1.x). The earlier ?changeCB / ?doubleClickCB keywords were
;;   wrong and are no longer used.
;; - hiCreateCyclicField ?callback, hiCreateBooleanButton ?callback,
;;   hiCreateButton, hiCreateAppForm ?buttonLayout 'Close, hiDisplayForm:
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

procedure(csaFormRefresh()
  when(boundp('csaReviewForm) && csaReviewForm
    csaReviewForm->items->choices = csaItemLabels()))

procedure(csaFormPick(@rest args)
  ;; the selected label starts with the item index
  let((sel)
    sel = car(if(isCallable('hiGetListBoxValue)
                 hiGetListBoxValue(csaReviewForm->items)
                 csaReviewForm->items->value))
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
        ?numRows 20 ?callback "csaFormPick()")
      hiCreateButton(?name 'prev ?buttonText "< Prev item" ?callback "csaPrev()")
      hiCreateButton(?name 'next ?buttonText "Next item >" ?callback "csaNext()")
      hiCreateButton(?name 'pcell ?buttonText "< Prev cell" ?callback "csaPrevCell()")
      hiCreateButton(?name 'ncell ?buttonText "Next cell >" ?callback "csaNextCell()")
      hiCreateButton(?name 'clear ?buttonText "Clear highlight" ?callback "csaClear()"))
    csaReviewForm = hiCreateAppForm(?name 'csaReviewForm ?formTitle "Latch / clock review"
                                    ?fields fields ?buttonLayout 'Close)
    hiDisplayForm(csaReviewForm)))
