;; csaReview.il -- show latches, clock trees and pulses found by
;; latchfind / pulsefind in Virtuoso schematics and highlight them.
;;
;; Input: a review file written by `skillview ... -o review.tsv` (see
;; ../README.md). Settings: csaConfig.il (load it first, or use csaLoad.il).
;;
;; CIW commands
;;   csaLoad("review.tsv")       read the file (top cell = csaTopLib/csaTopCell,
;;                               or the cellview in the current window)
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
;; in-house IC23.1 report in issue #29; calls marked [unverified in IC23.1]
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
procedure(csaLoad(file)
  let((port line f idx it n)
    port = infile(file)
    unless(port error("csaLoad: cannot open %s\n" file))
    csaItems = makeTable("csaItems" nil)
    csaCount = 0
    csaCur = -1
    csaCurCell = 0
    csaCvCache = makeTable("csaCvCache" nil)
    csaTopName = nil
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
    printf("csaLoad: %d items from %s, top %s\n" csaCount file
           if(csaTopCv sprintf(nil "%s/%s/%s" csaTopCv~>libName csaTopCv~>cellName csaTopCv~>viewName) "NOT FOUND"))
    when(and(csaTopCv csaTopName !equal(csaTopCv~>cellName csaTopName))
      warn("csaLoad: top cell is %s but the netlist top subckt is %s\n" csaTopCv~>cellName csaTopName))
    csaCount))

procedure(csaOpenTop()
  let((w cv)
    if(csaTopCell then
      cv = when(csaTopLib dbOpenCellViewByType(csaTopLib csaTopCell csaTopView nil "r"))
    else
      w = hiGetCurrentWindow()
      ;; [unverified] geGetTopLevelCellView: the cellview at the top of the
      ;; window's descend stack (falls back to the displayed cellview).
      cv = when(w car(errset(
             if(isCallable('geGetTopLevelCellView)
               geGetTopLevelCellView(w)
               geGetWindowCellView(w))))))
    unless(cv warn("csaLoad: no top cellview (set csaTopLib/csaTopCell or open the top schematic)\n"))
    cv))

;; ------------------------------------------------------ name candidates
procedure(csaInstNames(name)
  let((c)
    c = list(name)
    when(and(strlen(name) > 1 member(substring(name 1 1) csaInstPrefixes))
      c = append1(c substring(name 2)))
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

procedure(csaFindInst(cv name)
  let((found base)
    foreach(n csaInstNames(name)
      unless(found found = dbFindAnyInstByName(cv n)))
    ;; iterated instance: CDL XI0<3> / I0<3> vs schematic I0<0:7>
    when(and(!found rexMatchp("<[0-9]+>$" name))
      foreach(n csaInstNames(car(parseString(name "<")))
        unless(found
          foreach(i cv~>instances
            when(and(!found rexMatchp(strcat("^" n "<") i~>name)) found = i)))))
    found))

procedure(csaFindNet(cv name)
  let((found)
    foreach(n csaNetNames(name)
      unless(found found = dbFindNetByName(cv n)))
    found))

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
    unless(csaTopCv warn("csa: no top cellview, call csaLoad() with the top schematic open\n"))
    unless(or(cv null(csaTopCv))
      cv = csaTopCv
      ok = t
      foreach(name csaSplitPath(path)
        when(ok
          inst = csaFindInst(cv name)
          if(inst then
            cv = csaOpenMaster(inst)
            unless(cv
              warn("csa: no view %L of %s/%s for instance %s\n" csaViews inst~>libName inst~>cellName name)
              ok = nil)
          else
            warn("csa: instance %s not found in %s/%s (path %s)\n" name cv~>libName cv~>cellName path)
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
    cv = csaOpenPath(cell)
    unless(cv
      printf("csa: cannot open cell %s\n" cell)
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
