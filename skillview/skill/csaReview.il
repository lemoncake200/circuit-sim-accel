;; csaReview.il -- show latches, clock trees and pulses found by
;; latchfind / pulsefind in Virtuoso schematics and highlight them.
;;
;; Input: a review file written by `skillview ... -o review.tsv` (see
;; ../README.md). Settings: csaConfig.il (load it first, or use csaLoad.il).
;;
;; CIW commands
;;   csaLoad("review.tsv")       read the file (top cell = csaTopLib/csaTopCell,
;;                               or the cellview in the current window); clears
;;                               the highlights and every state of the previous top
;;   csaForm()                   the same in a form: top lib / cell / view, review
;;                               file, Load button, item list (csaForm.il)
;;   csaList()  csaList("latch") list items (kind: latch clock pulse finding)
;;   csaShow(3)                  show item 3 (its first cell)
;;   csaFind("P12")              show the item with this name (L3, P12, CK, PULSE0)
;;   csaNext() / csaPrev()       next / previous item (respects csaSetFilter)
;;   csaNextCell() / csaPrevCell()  other cells of the same item
;;   csaSetFilter("latch" t)     only latches, only those with review tags
;;   csaSetFilter(nil nil)       no filter
;;   csaShowNet("XA/XB/net1")    any flat net name from latchfind / pulsefind
;;   csaClear()                  remove the highlights
;;
;; TARGET VERSION: Virtuoso IC23.1. Written without access to Virtuoso and
;; without the IC23.1 SKILL references (they are behind Cadence Support login).
;; Plain SKILL (lists, tables, strings, file I/O) is standard. Virtuoso calls
;; were checked against public Cadence forum examples (mostly IC6.1.x) and the
;; IC23.1 report in issue #29; calls marked [unverified in IC23.1]
;; still need a check in the local documentation (cdnshelp). Each Virtuoso call
;; is wrapped in errset() so a mismatch prints a message instead of aborting.
;; The list of what to check is in ../README.md.

;; ------------------------------------------------------------------ state
;; csaItems: table index -> item (disembodied property list):
;;   ?kind ?name ?tags ?summary ?hl (list of (cell role obj local flat))
csaItems  = nil
csaCount  = 0
csaTopName = nil        ; top subckt name from the file header
csaCur    = -1          ; current item index
csaCurCell = 0          ; index into the current item's cell list
csaTopCv  = nil         ; top schematic cellview
csaWin    = nil         ; review window
csaSets   = nil         ; highlight sets currently shown
csaCvCache = nil        ; cell path -> cellview
csaFilterKind = nil
csaFilterTagged = nil
csaReviewFile = nil     ; last file given to csaLoad
csaNameIdx = nil        ; "lib/cell/view I|N" -> table UPPER name -> object (or 'many)
csaMapSeen = nil        ; CDL name -> schematic name, mappings already printed
csaMapPrinted = 0
csaLastErr = nil        ; last lookup failure, for the form status line
csaAlertCount = 0       ; csaAlert calls so far

;; ------------------------------------------------------------ small utils
procedure(csaField(s)
  ;; "-" means an empty field in the review file
  if(equal(s "-") then nil else s))

procedure(csaSplitPath(path)
  ;; "XA/XB" -> ("XA" "XB"); "." -> nil
  if(or(null(path) equal(path ".") equal(path "")) then nil else parseString(path "/")))

procedure(csaUniq(lst)
  let((out)
    foreach(x lst unless(member(x out) out = cons(x out)))
    reverse(out)))

procedure(csaLayer(role)
  let((e)
    e = assoc(role csaRoleLayers)
    if(e then cadr(e) else csaDefaultLayer)))

;; ---------------------------------------------------------------- loading
procedure(csaAlert(msg)
  ;; a failure the user must see: CIW, and a dialog box when the review form is
  ;; open. hiDisplayAppDBox keywords as in Cadence forum examples
  ;; [unverified in IC23.1]; if it fails the CIW line is still there.
  printf("csa: %s\n" msg)
  csaAlertCount = csaAlertCount + 1
  csaFormStatus(msg)
  when(and(boundp('csaReviewForm) csaReviewForm isCallable('hiDisplayAppDBox))
    errset(hiDisplayAppDBox(?name 'reviewAlertBox ?dboxBanner "csa review"
                            ?dboxText msg ?buttonLayout 'Close)))
  nil)

procedure(csaFormStatus(msg)
  ;; status line of the review form (csaForm.il), if it is open
  when(and(boundp('csaReviewForm) csaReviewForm)
    errset(csaReviewForm->status->value = msg)))

procedure(csaReset()
  ;; forget everything that belongs to the previous top: highlights, current
  ;; item, opened sub-cellviews, name indexes. Review H records are paths from
  ;; the top cell, so nothing of the old top may be reused.
  csaClear()
  csaItems = makeTable("csaItems" nil)
  csaCount = 0
  csaCur = -1
  csaCurCell = 0
  csaTopCv = nil
  csaTopName = nil
  csaCvCache = makeTable("csaCvCache" nil)
  csaNameIdx = makeTable("csaNameIdx" nil)
  csaMapSeen = makeTable("csaMapSeen" nil)
  csaMapPrinted = 0
  csaZoomWin = nil
  csaZoomBox = nil
  csaLastErr = nil
  t)

procedure(csaLoad(file)
  ;; returns the number of items, or nil when the file cannot be read
  ;; prog (not let) because of the early return()
  prog((port line f idx it n)
    port = when(and(stringp(file) isFile(file)) infile(file))
    unless(port
      return(csaAlert(sprintf(nil "cannot open review file %L" file))))
    csaReset()
    csaReviewFile = file
    n = 0
    while(gets(line port)
      n = n + 1
      ;; TAB and newline are the only separators, so spaces in a summary stay
      f = parseString(line "\t\n")
      cond(
        (null(f) nil)
        ;; each clause: (test body...)
        (equal(car(f) "#skillview")
          unless(equal(cadr(f) "1")
            warn("csaLoad: review file version %s, this package reads 1\n" cadr(f)))
          csaTopName = csaField(nth(2 f)))
        (and(equal(car(f) "I") length(f) >= 6)
          idx = atoi(nth(1 f))
          it = list(nil 'kind nth(2 f) 'name nth(3 f) 'tags csaField(nth(4 f))
                    'summary nth(5 f) 'hl nil)
          csaItems[idx] = it
          when(idx + 1 > csaCount csaCount = idx + 1))
        (and(equal(car(f) "H") length(f) >= 7)
          it = csaItems[atoi(nth(1 f))]
          when(it
            ;; (cell role obj local flat), built in reverse, fixed below
            it->hl = cons(list(nth(2 f) nth(3 f) nth(4 f) nth(5 f) nth(6 f)) it->hl)))
        (t warn("csaLoad: %s line %d not understood\n" file n))))
    close(port)
    for(i 0 csaCount - 1
      it = csaItems[i]
      when(it it->hl = reverse(it->hl)))
    csaTopCv = csaOpenTop()
    printf("csaLoad: %d items from %s, top %s, netlist top %s\n" csaCount file
           csaTopLabel() or(csaTopName "?"))
    when(and(csaTopCv csaTopName
             !equal(upperCase(csaTopCv~>cellName) upperCase(csaTopName)))
      csaAlert(sprintf(nil "top cell is %s but the review file's netlist top is %s: item paths will not match"
                       csaTopCv~>cellName csaTopName)))
    when(isCallable('csaFormRefresh) csaFormRefresh())
    return(csaCount)))

procedure(csaTopLabel()
  if(csaTopCv
    sprintf(nil "%s/%s/%s" csaTopCv~>libName csaTopCv~>cellName csaTopCv~>viewName)
    "NOT OPEN"))

procedure(csaOpenTop()
  let((w cv)
    cond(
      (and(csaTopCell !csaTopLib)
        csaAlert(sprintf(nil "top cell %s given without a top lib (csaTopLib)" csaTopCell)))
      (csaTopCell
        cv = car(errset(dbOpenCellViewByType(csaTopLib csaTopCell or(csaTopView "schematic") nil "r")))
        unless(cv
          csaAlert(sprintf(nil "cannot open top cellview %s/%s/%s"
                           csaTopLib csaTopCell or(csaTopView "schematic")))))
      (t
        w = hiGetCurrentWindow()
        ;; [unverified] geGetTopLevelCellView: the cellview at the top of the
        ;; window's descend stack (falls back to the displayed cellview).
        cv = when(w car(errset(
               if(isCallable('geGetTopLevelCellView)
                 geGetTopLevelCellView(w)
                 geGetWindowCellView(w)))))
        unless(cv
          csaAlert("no top cellview: give Top Lib / Cell, or open the top schematic in the current window"))))
    cv))

;; ------------------------------------------------------ name candidates
;; A review file holds CDL names; the schematic may spell them differently:
;;  - netlister prefixes, possibly more than one and in either case
;;    (schematic IA0 -> CDL XIA0 or xiA0; MN1<0> -> MMN1<0> or mxmN1<0>);
;;  - case (CDL is case-insensitive).
;; Candidates are tried from the closest to the furthest: the name itself, then
;; with 1, 2 ... leading characters of csaInstPrefixes removed (any case, at most
;; csaInstStripMax), then csaInstNameFn's names. Each candidate, closest first,
;; is looked up exactly, then without case when csaIgnoreCase is t.
procedure(csaInstNames(name)
  let((c k s ok)
    c = list(name)
    s = name
    k = 0
    ok = t
    while(and(ok k < or(csaInstStripMax 1) strlen(s) > 1)
      if(member(upperCase(substring(s 1 1)) mapcar(lambda((p) upperCase(p)) csaInstPrefixes))
        then s = substring(s 2) c = append1(c s) k = k + 1
        else ok = nil))
    when(csaInstNameFn c = append(c funcall(csaInstNameFn name)))
    csaUniq(c)))

procedure(csaNetNames(name)
  let((c p)
    c = list(name)
    ;; A<3> -> A[3]
    when(and(csaTryBrackets rexMatchp("<[0-9]+>$" name))
      p = parseString(name "<>")
      c = append1(c sprintf(nil "%s[%s]" car(p) cadr(p))))
    when(csaNetNameFn c = append(c funcall(csaNetNameFn name)))
    csaUniq(c)))

procedure(csaIndex(cv kind)
  ;; kind "I" (instances) or "N" (nets): UPPER name -> object, 'many when two
  ;; objects differ only in case (then no case-free match is made)
  let((key tab u)
    unless(csaNameIdx csaNameIdx = makeTable("csaNameIdx" nil))
    key = sprintf(nil "%s/%s/%s %s" cv~>libName cv~>cellName cv~>viewName kind)
    tab = csaNameIdx[key]
    unless(tab
      tab = makeTable(key nil)
      foreach(o if(equal(kind "I") cv~>instances cv~>nets)
        u = upperCase(o~>name)
        tab[u] = if(tab[u] 'many o))
      csaNameIdx[key] = tab)
    tab))

procedure(csaCaseFind(cv kind n)
  let((o tab)
    when(csaIgnoreCase
      tab = csaIndex(cv kind)
      o = tab[upperCase(n)]
      when(eq(o 'many)
        warn("csa: %s matches several names in %s/%s that differ only in case; not used\n"
             n cv~>libName cv~>cellName)
        o = nil))
    o))

procedure(csaNoteMap(cdl obj)
  ;; print each CDL -> schematic name mapping once per load (first 20), so a
  ;; wrong mapping can be seen in the CIW
  when(and(obj !equal(cdl obj~>name))
    unless(csaMapSeen csaMapSeen = makeTable("csaMapSeen" nil))
    unless(csaMapSeen[cdl]
      csaMapSeen[cdl] = obj~>name
      csaMapPrinted = csaMapPrinted + 1
      when(csaMapPrinted <= 20
        printf("csa: name %s -> %s%s\n" cdl obj~>name
               if(csaMapPrinted == 20 "  (further mappings not printed)" "")))))
  obj)

procedure(csaFindInst(cv name)
  let((found cands base)
    cands = csaInstNames(name)
    ;; closest candidate first, each exactly then without case: a further
    ;; candidate (more prefix removed) never wins over a closer one
    foreach(n cands
      unless(found found = or(dbFindAnyInstByName(cv n) csaCaseFind(cv "I" n))))
    ;; iterated instance: CDL XI0<3> / I0<3> vs schematic I0<0:7>
    when(and(!found rexMatchp("<[0-9]+>$" name))
      foreach(n csaInstNames(car(parseString(name "<")))
        unless(found
          foreach(i cv~>instances
            base = car(parseString(i~>name "<"))
            when(and(!found rexMatchp("<" i~>name)
                     or(equal(base n) and(csaIgnoreCase equal(upperCase(base) upperCase(n)))))
              found = i)))))
    csaNoteMap(name found)))

procedure(csaFindNet(cv name)
  let((found cands)
    cands = csaNetNames(name)
    foreach(n cands
      unless(found found = or(dbFindNetByName(cv n) csaCaseFind(cv "N" n))))
    csaNoteMap(name found)))

;; ------------------------------------------------------------- hierarchy
procedure(csaOpenMaster(inst)
  let((cv)
    foreach(v csaViews
      unless(cv cv = car(errset(dbOpenCellViewByType(inst~>libName inst~>cellName v nil "r")))))
    cv))

procedure(csaOpenPath(path)
  ;; cellview of the schematic at instance path "XA/XB" ("." = top), or nil
  let((cv inst ok)
    cv = csaCvCache[path]
    unless(csaTopCv csaLastErr = "no top cellview: load the review file with the top schematic (csaLoad / Load)")
    unless(or(cv null(csaTopCv))
      cv = csaTopCv
      ok = t
      foreach(name csaSplitPath(path)
        when(ok
          inst = csaFindInst(cv name)
          if(inst then
            cv = csaOpenMaster(inst)
            unless(cv
              csaLastErr = sprintf(nil "no view %L of %s/%s for instance %s" csaViews inst~>libName inst~>cellName name)
              warn("csa: %s\n" csaLastErr)
              ok = nil)
          else
            csaLastErr = sprintf(nil "instance %s not found in %s/%s (path %s)" name cv~>libName cv~>cellName path)
            warn("csa: %s\n" csaLastErr)
            ok = nil)))
      unless(ok cv = nil)
      when(cv csaCvCache[path] = cv))
    cv))

;; ------------------------------------------------------------- display
procedure(csaWindowFor(cv)
  ;; geOpen(?lib ?cell ?view ?mode) is the documented keyword form (Cadence forum,
  ;; IC6.1.x). Reusing a window with ?window is [unverified in IC23.1]; if it
  ;; fails, a new window is opened.
  let((w)
    when(and(!csaNewWindow csaWin member(csaWin hiGetWindowList()))
      w = car(errset(geOpen(?window csaWin ?lib cv~>libName ?cell cv~>cellName
                            ?view cv~>viewName ?mode "r"))))
    unless(w
      w = car(errset(geOpen(?lib cv~>libName ?cell cv~>cellName ?view cv~>viewName ?mode "r"))))
    unless(w warn("csa: could not open a window for %s/%s/%s\n" cv~>libName cv~>cellName cv~>viewName))
    when(w csaWin = w)
    w))

procedure(csaClear()
  ;; geDeleteHilightSet(set), guarded by geIsValidHilightSet as in Cadence
  ;; forum examples (IC6.1.x era) [unverified in IC23.1]
  foreach(s csaSets
    when(or(!isCallable('geIsValidHilightSet) car(errset(geIsValidHilightSet(s))))
      errset(geDeleteHilightSet(s))))
  csaSets = nil
  ;; hiRedraw so removed highlights disappear without a manual redraw (issue #29)
  errset(hiRedraw())
  t)

csaZoomWin = nil
csaZoomBox = nil
procedure(csaDoZoom()
  when(and(csaZoomWin csaZoomBox)
    errset(hiZoomIn(csaZoomWin csaZoomBox))))

procedure(csaSetFor(cv role sets)
  ;; one highlight set per layer; sets = assoc list (layer . set)
  ;; geCreateHilightSet takes the cellview, not the window: with a window it
  ;; returns nil (checked in IC23.1, issue #29). The highlighted objects come
  ;; from the same cv, so the set must be on it.
  ;; set->enable = t: the documented set attribute in forum examples (a set is
  ;; not drawn until enabled) [unverified in IC23.1]
  let((lpp e s)
    lpp = csaLayer(role)
    e = assoc(lpp sets)
    if(e then list(cdr(e) sets)
    else
      s = car(errset(geCreateHilightSet(cv lpp)))
      when(s
        s->enable = t
        csaSets = cons(s csaSets))
      list(s cons(cons(lpp s) sets)))))

procedure(csaAdd(set obj)
  ;; geAddHilightFig(set fig): geAddHilightObject does not exist in IC23.1
  ;; (issue #29). For a net the wires and pins are added; a net object itself
  ;; is not a figure, so it is only tried when the net has no figures.
  ;; [unverified] geAddHilightFig on an instance and on a bare net
  let((figs)
    when(set
      if(equal(obj~>objType "net") then
        figs = append(obj~>figs foreach(mapcan p obj~>pins p~>figs))
        if(figs then foreach(fg figs errset(geAddHilightFig(set fg)))
        else errset(geAddHilightFig(set obj)))
      else errset(geAddHilightFig(set obj))))))

procedure(csaBox(objs)
  ;; bounding box of the shown objects
  let((llx lly urx ury b)
    foreach(o objs
      foreach(fg if(equal(o~>objType "net") o~>figs list(o))
        b = fg~>bBox
        when(b
          llx = if(llx min(llx caar(b)) caar(b))
          lly = if(lly min(lly cadar(b)) cadar(b))
          urx = if(urx max(urx caadr(b)) caadr(b))
          ury = if(ury max(ury cadadr(b)) cadadr(b)))))
    when(llx list(list(llx lly) list(urx ury)))))

procedure(csaShowEntries(cell entries title)
  ;; open the schematic at `cell` and highlight entries = list of (cell role obj local flat)
  ;; prog (not let) because of the early return()s
  prog((cv w sets r obj shown missing box m)
    csaClear()
    csaLastErr = nil
    cv = csaOpenPath(cell)
    unless(cv
      csaAlert(sprintf(nil "cannot open cell %s: %s" cell or(csaLastErr "?")))
      return(nil))
    w = csaWindowFor(cv)
    unless(w return(nil))
    foreach(e entries
      obj = if(equal(nth(2 e) "N") then csaFindNet(cv nth(3 e)) else csaFindInst(cv nth(3 e)))
      if(obj then
        r = csaSetFor(cv nth(1 e) sets)
        sets = cadr(r)
        csaAdd(car(r) obj)
        shown = cons(obj shown)
        when(csaVerbose printf("  %-8s %s %-20s (%s)\n" nth(1 e) nth(2 e) nth(3 e) nth(4 e)))
      else
        missing = cons(e missing)))
    printf("%s\n  cell %s = %s/%s, %d shown" title if(equal(cell ".") "top" cell)
           cv~>libName cv~>cellName length(shown))
    when(missing
      printf(", %d not found:" length(missing))
      foreach(e reverse(missing) printf(" %s:%s(%s)" nth(1 e) nth(3 e) nth(4 e))))
    printf("\n")
    csaFormStatus(if(missing
      sprintf(nil "%s: %d shown, %d NOT FOUND (first: %s), see CIW" if(equal(cell ".") "top" cell)
              length(shown) length(missing) nth(3 car(last(missing))))
      sprintf(nil "%s: %d shown" if(equal(cell ".") "top" cell) length(shown))))
    ;; hiZoomIn(window bBox), as in forum examples [unverified in IC23.1].
    ;; geOpen does its own fit; a zoom issued right after it can be undone by
    ;; that, so it is queued with hiEnqueueCmd when available (Cadence forum
    ;; advice for the same problem) and run directly otherwise.
    when(and(csaZoom shown)
      box = csaBox(shown)
      when(box
        m = max(0.5 0.1 * max(caadr(box) - caar(box) cadadr(box) - cadar(box)))
        csaZoomWin = w
        csaZoomBox = list(list(caar(box) - m cadar(box) - m)
                          list(caadr(box) + m cadadr(box) + m))
        if(isCallable('hiEnqueueCmd)
          errset(hiEnqueueCmd("csaDoZoom()"))
          csaDoZoom())))
    ;; without this the new highlights may not show until the next redraw (issue #29)
    errset(hiRedraw())
    return(length(shown))))

;; ------------------------------------------------------------- items
procedure(csaCells(it)
  csaUniq(mapcar(lambda((e) car(e)) it->hl)))

procedure(csaShow(idx @optional (cellIdx 0))
  prog((it cells cell)
    it = when(csaItems csaItems[idx])
    unless(it
      printf("csa: no item %L (0..%d)\n" idx csaCount - 1)
      return(nil))
    cells = csaCells(it)
    when(cellIdx >= length(cells) cellIdx = 0)
    when(cellIdx < 0 cellIdx = length(cells) - 1)
    csaCur = idx
    csaCurCell = cellIdx
    cell = nth(cellIdx cells)
    return(csaShowEntries(cell setof(e it->hl equal(car(e) cell))
      sprintf(nil "[%d/%d] %s %s: %s%s  (cell %d/%d)" idx csaCount - 1 it->kind it->name it->summary
              if(it->tags strcat("  review: " it->tags) "") cellIdx + 1 length(cells))))))

procedure(csaPass(it)
  and(it
      or(null(csaFilterKind) equal(it->kind csaFilterKind))
      or(null(csaFilterTagged) it->tags)))

procedure(csaStep(dir)
  let((i found)
    ;; from "nothing shown yet", next starts at 0 and prev at the last item
    i = if(csaCur < 0 then if(dir > 0 then -1 else csaCount) else csaCur)
    for(k 1 csaCount
      unless(found
        i = mod(i + dir + csaCount csaCount)
        when(csaPass(csaItems[i]) found = i)))
    if(found then csaShow(found) else printf("csa: no item matches the filter\n"))))

procedure(csaNext() csaStep(1))
procedure(csaPrev() csaStep(-1))
procedure(csaNextCell() when(csaCur >= 0 csaShow(csaCur csaCurCell + 1)))
procedure(csaPrevCell() when(csaCur >= 0 csaShow(csaCur csaCurCell - 1)))

procedure(csaSetFilter(kind tagged)
  csaFilterKind = kind
  csaFilterTagged = tagged
  printf("csa: filter kind=%L review-tagged-only=%L\n" kind tagged)
  t)

procedure(csaList(@optional kind)
  let((it n)
    n = 0
    for(i 0 csaCount - 1
      it = csaItems[i]
      when(and(it or(null(kind) equal(it->kind kind)))
        n = n + 1
        printf("%5d %-7s %-10s %s%s\n" i it->kind it->name it->summary
               if(it->tags strcat("  review: " it->tags) ""))))
    n))

procedure(csaFind(name)
  let((found it)
    for(i 0 csaCount - 1
      it = csaItems[i]
      when(and(!found it equal(it->name name)) found = i))
    if(found then csaShow(found) else printf("csa: no item named %s\n" name))))

procedure(csaShowNet(flat)
  ;; flat name "XA/XB/n1" -> net n1 in the schematic at XA/XB
  let((p cell)
    p = parseString(flat "/")
    cell = if(cdr(p) buildString(reverse(cdr(reverse(p))) "/") ".")
    csaShowEntries(cell list(list(cell "ctrl" "N" car(last(p)) flat)) flat)))

;; Items for the form (csaForm.il)
procedure(csaItemLabels()
  let((it out)
    for(i 0 csaCount - 1
      it = csaItems[i]
      when(csaPass(it)
        out = cons(sprintf(nil "%d %s %s %s%s" i it->kind it->name it->summary
                           if(it->tags strcat("  [" it->tags "]") "")) out)))
    reverse(out)))
