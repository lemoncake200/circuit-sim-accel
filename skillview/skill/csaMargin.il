;; csaMargin.il -- steps C and D of the analysis flow: margin points
;; (latch data input x clock / pulse ctrl net) and the probe hook.
;;
;;   C  csaMarginLoad("run_001/margins.tsv")  read the file written by
;;                                skillview --margins (csaRunAnalysis loads it)
;;      csaMarginList()  csaMarginList(50)    print rows (that pass the filter)
;;      csaMarginSetFilter("PULSE")           regex on latch, class, root, cell,
;;                                            nets and review codes; nil = all
;;      csaMarginShow(12)                     open the latch cell of row 12 and
;;                                            highlight its data and ctrl nets
;;   D  csaProbe(rows)                        call csaProbeFn with the rows
;;      csaProbe()                            ... with every row passing the filter
;;
;; A row is a disembodied property list whose keys are the column names of the
;; file's "#M" header line (see skillview/src/margin.rs), so a column added to
;; the file appears here without a change:
;;   row->id        row number (integer)
;;   row->latch     latch name (P<id> = pulsefind id, L<n> = latchfind order)
;;   row->class     TransparentLatch, ClockedRegenerative, ...
;;   row->root      clock root of the latch (TOP clock, PULSE0, XA/PULSE1, ...)
;;   row->cell      latch cell: CDL instance path ("." = top)
;;   row->data_cell, row->data    where the data input is named, and its name there
;;   row->ctrl_cell, row->ctrl    the same for the ctrl net
;;   row->ctrl_root, row->ctrl_phase   root of the ctrl net, "+" / "-" / "?"
;;   row->data_flat, row->ctrl_flat    flat CDL names (top-most spelling)
;;   row->review    list of review codes (nil = clean), e.g. ("no_input")
;; Empty fields ("-") are nil. Names are CDL names; csaMarginSch(row) maps them
;; to schematic names through the open design (csaConfig.il name rules).
;;
;; Probe hook (step D): csaProbeFn (csaConfig.il) names a procedure taking the
;; list of rows. The default, csaProbeStub, only writes probe_points.tsv next
;; to the margin file. A site probe procedure looks like
;;   procedure(myProbe(rows)
;;     foreach(r rows
;;       let((s)
;;         s = csaMarginSch(r)       ; schematic names, or nil
;;         when(s  ... create the probe at s->cell, nets s->data and s->ctrl ...)))
;;     length(rows))
;;   csaProbeFn = 'myProbe

;; ------------------------------------------------------------------ state
csaMRows  = nil           ; all rows, file order
csaMShown = nil           ; rows passing the filter
csaMFile  = nil
csaMTop   = nil           ; top subckt from the file header
csaMFilter = nil

;; ---------------------------------------------------------------- loading
procedure(csaMarginValue(col v)
  cond(
    (equal(v "-") nil)
    (eq(col 'id) atoi(v))
    (eq(col 'review) parseString(v ","))
    (t v)))

procedure(csaMarginLoad(file)
  let((port line f cols row rows n)
    port = infile(file)
    unless(port error("csaMarginLoad: cannot open %s\n" file))
    n = 0
    csaMTop = nil
    while(gets(line port)
      n = n + 1
      ;; TAB / newline separated; empty fields are written as "-"
      f = parseString(line "\t\n")
      cond(
        (null(f) nil)
        (equal(car(f) "#csamargin")
          unless(equal(cadr(f) "1")
            warn("csaMarginLoad: margin file version %s, this package reads 1\n" cadr(f)))
          csaMTop = csaMarginValue(nil nth(2 f)))
        (equal(car(f) "#M")
          cols = mapcar('stringToSymbol cdr(f)))
        (and(equal(car(f) "M") cols)
          row = list(nil)
          foreach((c v) cols cdr(f) putprop(row csaMarginValue(c v) c))
          rows = cons(row rows))
        (t warn("csaMarginLoad: %s line %d not understood\n" file n))))
    close(port)
    csaMRows = reverse(rows)
    csaMFile = file
    ;; same top cellview / cache as the review package (csaReview.il)
    unless(csaCvCache csaCvCache = makeTable("csaCvCache" nil))
    unless(csaTopCv csaTopCv = csaOpenTop())
    when(and(csaTopCv csaMTop !equal(csaTopCv~>cellName csaMTop))
      warn("csaMarginLoad: top cell is %s but the netlist top subckt is %s\n" csaTopCv~>cellName csaMTop))
    csaMarginSetFilter(csaMFilter)
    printf("csaMarginLoad: %d margin rows (%d latches) from %s\n" length(csaMRows)
           length(csaUniq(mapcar(lambda((r) r->latch) csaMRows))) file)
    csaMarginRefreshForm()
    length(csaMRows)))

;; ------------------------------------------------------------- filtering
procedure(csaMarginText(r)
  buildString(mapcar(lambda((x) or(x "-"))
    list(r->latch r->class r->root r->cell r->data r->ctrl r->ctrl_root
         r->data_flat r->ctrl_flat buildString(r->review ","))) " "))

procedure(csaMarginSetFilter(pattern)
  ;; regex (rexCompile syntax) on csaMarginText(row); nil or "" = all rows
  when(equal(pattern "") pattern = nil)
  cond(
    (null(pattern) csaMShown = csaMRows)
    (car(errset(rexCompile(pattern)))
      csaMShown = setof(r csaMRows rexExecute(csaMarginText(r))))
    (t warn("csaMarginSetFilter: bad pattern %L\n" pattern)
       pattern = nil
       csaMShown = csaMRows))
  csaMFilter = pattern
  length(csaMShown))

procedure(csaMarginRows() csaMShown)

procedure(csaMarginRow(id)
  ;; row by its id (the number in the first column of csaMarginList)
  car(setof(r csaMRows equal(r->id id))))

procedure(csaMarginLabel(r)
  sprintf(nil "%d %s %s  %s%s / %s%s(%s)%s" r->id r->latch or(r->cell ".")
          if(equal(r->data_cell r->cell) "" strcat(or(r->data_cell ".") ":")) or(r->data "-")
          if(equal(r->ctrl_cell r->cell) "" strcat(or(r->ctrl_cell ".") ":")) or(r->ctrl "-")
          or(r->ctrl_phase "?")
          if(r->review strcat("  [" buildString(r->review ",") "]") "")))

procedure(csaMarginList(@optional (max 200))
  let((k)
    k = 0
    foreach(r csaMShown
      when(k < max printf("%s\n" csaMarginLabel(r)))
      k = k + 1)
    when(k > max printf("... %d more (csaMarginList(%d))\n" k - max k))
    k))

;; --------------------------------------------------------------- display
procedure(csaMarginShow(r)
  ;; open the latch cell of row r (a row or its id) and highlight data and ctrl
  let((ents other)
    when(integerp(r) r = csaMarginRow(r))
    unless(r error("csaMarginShow: no such row\n"))
    foreach(e list(list('data "data" r->data_cell r->data r->data_flat)
                   list('ctrl "ctrl" r->ctrl_cell r->ctrl r->ctrl_flat))
      when(nth(3 e)
        if(equal(nth(2 e) r->cell)
          ents = cons(list(r->cell nth(1 e) "N" nth(3 e) nth(4 e)) ents)
          other = cons(e other))))
    csaShowEntries(or(r->cell ".") reverse(ents)
      sprintf(nil "[margin %d] %s %s root=%s ctrl %s(%s)%s" r->id r->latch r->class r->root
              or(r->ctrl "-") or(r->ctrl_phase "?")
              if(r->review strcat("  review: " buildString(r->review ",")) "")))
    foreach(e reverse(other)
      printf("  %s net %s is in cell %s, not in the latch cell: csaShowNet(%L)\n"
             nth(1 e) nth(3 e) or(nth(2 e) ".") nth(4 e)))
    t))

;; -------------------------------------------------- schematic names (for D)
procedure(csaSchInstPath(path)
  ;; CDL instance path -> list(schematic instance path, cellview) or nil.
  ;; Uses the name rules of csaConfig.il (prefix strip, name hooks). A bit of an
  ;; iterated instance (CDL XI0<3>, schematic I0<0:7>) is named I0<3>.
  prog((cv names inst nm p)
    unless(csaTopCv return(nil))
    cv = csaTopCv
    foreach(c csaSplitPath(path)
      inst = csaFindInst(cv c)
      unless(inst return(nil))
      nm = inst~>name
      when(and(rexMatchp("<[0-9]+>$" c) rexMatchp("<.*>$" nm) !rexMatchp("<[0-9]+>$" nm))
        p = parseString(c "<>")
        nm = sprintf(nil "%s<%s>" car(parseString(nm "<")) car(last(p))))
      names = cons(nm names)
      cv = csaOpenMaster(inst)
      unless(cv return(nil)))
    return(list(buildString(reverse(names) "/") cv))))

procedure(csaSchNet(cell name)
  ;; schematic name of CDL net `name` in CDL cell `cell`, or nil
  let((p net)
    p = csaSchInstPath(cell)
    net = when(and(p name) csaFindNet(cadr(p) name))
    when(net net~>name)))

procedure(csaMarginSch(r)
  ;; schematic names of a row: ?cell (instance path, "" = top) ?data ?ctrl
  ;; (net names in that cell) ?dataCell ?ctrlCell; nil when the latch cell is
  ;; not found. data / ctrl are nil when not found (see CIW warnings).
  let((c)
    c = csaSchInstPath(or(r->cell "."))
    when(c
      list(nil 'cell car(c)
           'dataCell car(csaSchInstPath(or(r->data_cell ".")))
           'data when(r->data csaSchNet(or(r->data_cell ".") r->data))
           'ctrlCell car(csaSchInstPath(or(r->ctrl_cell ".")))
           'ctrl when(r->ctrl csaSchNet(or(r->ctrl_cell ".") r->ctrl))))))

;; ------------------------------------------------------------- D: probes
procedure(csaProbe(@optional rows)
  ;; hand rows (default: every row passing the filter) to csaProbeFn
  unless(rows rows = csaMShown)
  cond(
    (null(rows) printf("csaProbe: no rows (load a margin file first)\n") nil)
    (!csaProbeFn printf("csaProbe: csaProbeFn is not set (csaConfig.il)\n") nil)
    (t
      printf("csaProbe: %d rows -> %s\n" length(rows) csaProbeFn)
      funcall(csaProbeFn rows))))

procedure(csaProbeStub(rows)
  ;; Default probe step: no probes, only a list of what would be probed, with
  ;; schematic names where the design is open. Replace with csaProbeFn.
  let((file p s n)
    file = strcat(if(csaMFile csaDirOf(csaMFile) ".") "/probe_points.tsv")
    p = outfile(file "w")
    unless(p error("csaProbeStub: cannot write %s\n" file))
    fprintf(p "#id\tlatch\troot\tsch_cell\tdata\tctrl\tctrl_phase\tdata_flat\tctrl_flat\treview\n")
    n = 0
    foreach(r rows
      s = car(errset(csaMarginSch(r)))
      when(and(s s->data s->ctrl) n = n + 1)
      fprintf(p "%d\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n" r->id r->latch or(r->root "-")
              if(s if(equal(s->cell "") "." s->cell) "?")
              or(when(s s->data) "?") or(when(s s->ctrl) "?") or(r->ctrl_phase "?")
              or(r->data_flat "-") or(r->ctrl_flat "-")
              if(r->review buildString(r->review ",") "-")))
    close(p)
    printf("csaProbeStub: %d rows (%d with both nets found in the schematic) -> %s\n" length(rows) n file)
    printf("csaProbeStub: no probes were made. Set csaProbeFn to your probe procedure (csaConfig.il)\n")
    file))

procedure(csaDirOf(path)
  ;; "/a/b/c.tsv" -> "/a/b"; "c.tsv" -> "."
  let((p)
    p = parseString(path "/")
    cond(
      (null(cdr(p)) ".")
      (t strcat(if(equal(substring(path 1 1) "/") "/" "")
                buildString(reverse(cdr(reverse(p))) "/"))))))

procedure(csaMarginRefreshForm()
  ;; update the flow form's row list when it is open (csaFlowForm.il)
  when(and(boundp('csaFlowFormObj) csaFlowFormObj isCallable('csaFFRows))
    errset(csaFFRows()))
  t)
