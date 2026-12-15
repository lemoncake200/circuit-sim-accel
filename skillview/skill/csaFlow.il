;; csaFlow.il -- steps A and B of the analysis flow, run as background
;; processes so Virtuoso stays responsive.
;;
;;   A  csaExportCdl()                       CDL of the schematic in the current window
;;      csaExportCdl("LIB" "CELL" "schematic")
;;   B  csaRunAnalysis("chip.cdl" "TOP" list("CK" "WCK"))
;;      csaRunAnalysis(list("cells.cdl" "chip.cdl") "TOP" list("CK"))
;;      (arguments left out / nil come from csaConfig.il; the CDL defaults to
;;      the last csaExportCdl result)
;;   csaFlowStop()        stop the running step (a second call kills the shell)
;;   csaFlowBusy()        t while a step runs
;;   csaFlowLog()         open the log of the last step
;;
;; Each step gets its own directory under csaRunRoot (cdl_NNN, run_NNN) with
;; the shell script it ran (re-runnable by hand: sh run.sh), its log and its
;; outputs. Step B ends by loading margins.tsv (csaMargin.il).
;;
;; The work is done by csaCdlOut.sh / csaRun.sh next to this file, started
;; with ipcBeginProcess. Their output is shown in the CIW and in the form's
;; status line and kept in <step>.log.
;;
;; VERIFICATION STATUS (target: Virtuoso IC23.1, not run there yet):
;; - ipcBeginProcess(cmd "" dataHandler errHandler postFunc) with handler
;;   symbols, handlers called as (childId data) and (childId exitStatus);
;;   ipcIsAliveProcess, ipcKillProcess: [unverified in IC23.1] (IPC SKILL
;;   reference of the installation).
;; - The si batch command line and si.env keys: [unverified in IC23.1]
;;   (csaCdlOut.sh, csaConfig.il).
;; - view(file): [unverified in IC23.1]; the log path is printed as well.

;; ------------------------------------------------------------------ state
csaFlowCid = nil          ; ipc child of the running step
csaFlowJob = nil          ; running / last step: ?kind ?dir ?log ?port ?onDone ...
csaFlowCdl = nil          ; CDL written by the last successful csaExportCdl
csaFlowCdlTop = nil       ; its top cell name
csaFlowRunDir = nil       ; directory of the last csaRunAnalysis
csaFlowStatusFn = nil     ; procedure symbol called with each status line (the form)

;; ------------------------------------------------------------ small utils
procedure(csaFlowStatus(msg)
  when(csaFlowStatusFn errset(funcall(csaFlowStatusFn msg)))
  msg)

procedure(csaQ(s @rest more)
  ;; single-quote a value for the generated sh script; values holding a quote
  ;; are refused instead of escaped (paths and net names never need one).
  ;; Several pieces are joined first: csaQ(dir "/x.sh") = csaQ(strcat(dir "/x.sh")).
  when(more s = apply('strcat cons(s more)))
  when(rexMatchp("'" s)
    error("csa: value with a single quote is not supported: %s\n" s))
  strcat("'" s "'"))

procedure(csaNoSpace(what s)
  when(rexMatchp("[ \t]" s)
    error("csa: %s must not contain spaces: %s\n" what s))
  s)

procedure(csaAbs(path)
  ;; absolute path (relative = to Virtuoso's working directory)
  if(and(stringp(path) strlen(path) > 0 equal(substring(path 1 1) "/"))
    path
    strcat(getWorkingDir() "/" path)))

procedure(csaMkdirs(path)
  ;; mkdir -p
  let((cur)
    cur = ""
    foreach(c parseString(path "/")
      cur = strcat(cur "/" c)
      unless(isDir(cur) createDir(cur)))
    isDir(path)))

procedure(csaRunRootDir()
  csaAbs(or(csaRunRoot "csa_runs")))

procedure(csaNewRunDir(kind)
  ;; <csaRunRoot>/<kind>_NNN, first unused number
  let((root dir n)
    root = csaRunRootDir()
    csaNoSpace("run directory" root)
    unless(csaMkdirs(root) error("csa: cannot create %s\n" root))
    n = 1
    dir = sprintf(nil "%s/%s_%03d" root kind n)
    while(or(isDir(dir) isFile(dir))
      n = n + 1
      dir = sprintf(nil "%s/%s_%03d" root kind n))
    unless(createDir(dir) error("csa: cannot create %s\n" dir))
    dir))

procedure(csaWriteLines(file lines)
  let((p)
    p = outfile(file "w")
    unless(p error("csa: cannot write %s\n" file))
    foreach(l lines fprintf(p "%s\n" l))
    close(p)
    file))

;; --------------------------------------------------------- background job
procedure(csaFlowBusy()
  and(csaFlowCid car(errset(ipcIsAliveProcess(csaFlowCid))) t))

procedure(csaFlowSpawn(kind dir script onDone)
  ;; run `csaShell script` in the background; onDone(job exitStatus) at the end
  let((log port cid)
    when(csaFlowBusy()
      error("csa: a %s step is still running (csaFlowStop() to stop it)\n" csaFlowJob->kind))
    log = strcat(dir "/" kind ".log")
    port = outfile(log "w")
    csaFlowJob = list(nil 'kind kind 'dir dir 'log log 'port port 'onDone onDone 'last "")
    cid = car(errset(ipcBeginProcess(sprintf(nil "%s %s" csaShell script) ""
                                     'csaFlowOnData 'csaFlowOnData 'csaFlowOnExit)))
    unless(cid
      when(port close(port))
      csaFlowJob->port = nil
      error("csa: ipcBeginProcess failed for %s\n" script))
    csaFlowCid = cid
    csaFlowStatus(sprintf(nil "%s: started (%s)" kind dir))
    printf("csa: %s started in the background; log %s\n" kind log)
    cid))

procedure(csaFlowOnData(cid data)
  ;; output of the step (stdout and stderr): CIW, log file, status line
  let((lines)
    when(and(csaFlowJob csaFlowJob->port) fprintf(csaFlowJob->port "%s" data))
    printf("%s" data)
    lines = parseString(data "\n")
    when(lines
      csaFlowJob->last = car(last(lines))
      csaFlowStatus(sprintf(nil "%s: %s" csaFlowJob->kind csaFlowJob->last)))
    t))

procedure(csaFlowOnExit(cid status)
  let((job)
    job = csaFlowJob
    csaFlowCid = nil
    when(and(job job->port)
      close(job->port)
      job->port = nil)
    when(job
      job->status = status
      csaFlowStatus(sprintf(nil "%s: %s (exit %L)" job->kind
                            if(equal(status 0) "done" "FAILED") status))
      unless(equal(status 0)
        printf("csa: %s failed (exit %L), log %s\n" job->kind status job->log))
      when(job->onDone errset(funcall(job->onDone job status) t)))
    t))

procedure(csaFlowStop(@optional force)
  ;; ask the step's script to stop its tool (it then exits by itself);
  ;; force (or a second call) kills the shell as well
  cond(
    (!csaFlowBusy() printf("csa: nothing is running\n") nil)
    (t
      when(csaFlowJob->stopAsked force = t)
      csaFlowJob->stopAsked = t
      errset(ipcBeginProcess(sprintf(nil "%s %s --stop %s" csaShell
                                     csaQ(strcat(csaSkillDir "/csaRun.sh")) csaQ(csaFlowJob->dir))))
      when(force errset(ipcKillProcess(csaFlowCid)))
      csaFlowStatus(sprintf(nil "%s: stopping" csaFlowJob->kind))
      t)))

procedure(csaFlowLog()
  let((f)
    f = when(csaFlowJob csaFlowJob->log)
    cond(
      (null(f) printf("csa: no step has run yet\n") nil)
      (t
        printf("csa: log %s\n" f)
        unless(car(errset(view(f))) printf("csa: view() failed; open %s by hand\n" f))
        f))))

;; ------------------------------------------------------------- A: CDL out
procedure(csaCurrentCv()
  let((w)
    w = hiGetCurrentWindow()
    when(w car(errset(
      if(isCallable('geGetTopLevelCellView)
        geGetTopLevelCellView(w)
        geGetWindowCellView(w)))))))

procedure(csaSiEnv(lib cell view dir file)
  ;; si.env for a CDL (auCdl) netlist of lib/cell/view
  append(
    list(
      sprintf(nil "simLibName = %L" lib)
      sprintf(nil "simCellName = %L" cell)
      sprintf(nil "simViewName = %L" view)
      "simSimulator = \"auCdl\""
      "simNotIncremental = 't"
      "simReNetlistAll = nil"
      sprintf(nil "simViewList = '%L" csaSiViewList)
      sprintf(nil "simStopList = '%L" csaSiStopList)
      "simNetlistHier = 't"
      sprintf(nil "simRunDir = %L" dir)
      sprintf(nil "hnlNetlistFileName = %L" file))
    csaSiEnvExtra))

procedure(csaExportCdl(@optional lib cell view)
  ;; Step A: write <run>/<cell>.cdl in the background. Without arguments the
  ;; schematic in the current window is used (save it first: si reads disk).
  let((cv dir sidir out script)
    unless(and(lib cell)
      cv = csaCurrentCv()
      unless(cv error("csaExportCdl: no cellview in the current window; give lib cell view\n"))
      when(cv~>modifiedButNotSaved
        warn("csaExportCdl: %s/%s has unsaved changes; the netlist is made from the saved version\n"
             cv~>libName cv~>cellName))
      lib = cv~>libName
      cell = cv~>cellName
      unless(view view = cv~>viewName))
    unless(view view = "schematic")
    dir = csaNewRunDir("cdl")
    out = strcat(dir "/" cell ".cdl")
    if(csaCdlCommandFn then
      script = csaWriteLines(strcat(dir "/cdl.sh") list(
        "#!/bin/sh"
        "# CDL export, written by csaFlow.il (site command from csaCdlCommandFn)"
        strcat("cd " csaQ(dir) " || exit 2")
        strcat("( " funcall(csaCdlCommandFn lib cell view out dir) " ) &")
        "echo $! > pid; wait $!; rc=$?; rm -f pid; echo $rc > status"
        strcat("[ $rc = 0 ] && [ -s " csaQ(out) " ] && echo \"[csa] CDL written: \"" csaQ(out) " && exit 0")
        strcat("echo \"[csa] CDL export failed (exit $rc) or no file \"" csaQ(out))
        "[ $rc = 0 ] && exit 4; exit $rc"))
    else
      sidir = strcat(dir "/si")
      createDir(sidir)
      csaWriteLines(strcat(sidir "/si.env") csaSiEnv(lib cell view sidir strcat(cell ".cdl")))
      script = csaWriteLines(strcat(dir "/cdl.sh") list(
        "#!/bin/sh"
        "# CDL export with si, written by csaFlow.il; re-run by hand: sh cdl.sh"
        strcat("CSA_SI=" csaQ(csaSiCmd) "; export CSA_SI")
        strcat("CSA_CDSLIB=" csaQ(csaAbs(or(csaCdsLib "cds.lib"))) "; export CSA_CDSLIB")
        strcat("CSA_BASIC=" csaQ(cond((stringp(csaBasicLib) csaBasicLib) (csaBasicLib "auto") (t ""))) "; export CSA_BASIC")
        strcat("CSA_NETLISTING_MODE=" csaQ(or(csaNetlistingMode "")) "; export CSA_NETLISTING_MODE")
        strcat("exec /bin/sh " csaQ(strcat(csaSkillDir "/csaCdlOut.sh")) " " csaQ(sidir) " " csaQ(out)))))
    csaFlowSpawn("cdl" dir script 'csaFlowCdlDone)
    csaFlowJob->out = out
    csaFlowJob->top = cell
    printf("csaExportCdl: %s/%s/%s -> %s\n" lib cell view out)
    out))

procedure(csaFlowCdlDone(job status)
  when(and(equal(status 0) isFile(job->out))
    csaFlowCdl = job->out
    csaFlowCdlTop = job->top
    when(isCallable('csaFFset)
      csaFFset('cdl csaFlowCdl)
      csaFFset('top csaFlowCdlTop))
    printf("csa: CDL ready: %s (top %s). Next: csaRunAnalysis()\n" csaFlowCdl csaFlowCdlTop)))

;; ------------------------------------------------------------ B: analysis
procedure(csaRunAnalysis(@optional cdl top clocks)
  ;; Step B: pulsefind (or latchfind) + skillview --margins in the background.
  ;; cdl: file or list of files (default: last csaExportCdl output);
  ;; top: top subckt (default: its cell, else csaTopCell, else the current cell);
  ;; clocks: TOP clock nets (default csaClocks).
  let((files dir script cv lines)
    files = cond(
      (null(cdl) list(csaFlowCdl))
      (listp(cdl) cdl)
      (t list(cdl)))
    unless(car(files)
      error("csaRunAnalysis: no CDL file (give one, or run csaExportCdl() first)\n"))
    files = mapcar('csaAbs append(csaExtraCdl files))
    unless(files
      error("csaRunAnalysis: no CDL file (give one, or run csaExportCdl() first)\n"))
    foreach(f files unless(isFile(f) error("csaRunAnalysis: no such file %s\n" f)))
    unless(top
      top = cond(
        (and(null(cdl) csaFlowCdlTop) csaFlowCdlTop)
        (csaTopCell csaTopCell)
        (t cv = csaCurrentCv() when(cv cv~>cellName))))
    unless(top error("csaRunAnalysis: give the top subckt name\n"))
    unless(clocks clocks = csaClocks)
    when(stringp(clocks) clocks = parseString(clocks " ,"))
    unless(clocks error("csaRunAnalysis: give the TOP clock nets (or set csaClocks)\n"))
    foreach(c clocks csaNoSpace("clock net" c))
    csaNoSpace("top" top)
    when(csaRules unless(isFile(csaAbs(csaRules)) error("csaRunAnalysis: no rules file %s\n" csaRules)))
    dir = csaNewRunDir("run")
    lines = list(
      "#!/bin/sh"
      "# analysis run, written by csaFlow.il; re-run by hand: sh run.sh"
      strcat("CSA_BIN=" csaQ(or(csaBinDir "")) "; export CSA_BIN")
      strcat("CSA_BACKEND=" csaQ(csaBackend) "; export CSA_BACKEND")
      strcat("CSA_HIER=" if(csaHier "1" "0") "; export CSA_HIER")
      strcat("CSA_TOP=" csaQ(top) "; export CSA_TOP")
      strcat("CSA_CLOCKS=" csaQ(buildString(clocks " ")) "; export CSA_CLOCKS")
      strcat("CSA_RULES=" csaQ(if(csaRules csaAbs(csaRules) "")) "; export CSA_RULES")
      strcat("CSA_EXTRA=" csaQ(or(csaExtraArgs "")) "; export CSA_EXTRA")
      strcat("CSA_REVIEW=" if(csaWriteReview "1" "0") "; export CSA_REVIEW")
      buildString(append(list("exec /bin/sh" csaQ(strcat(csaSkillDir "/csaRun.sh")) csaQ(dir))
                         mapcar('csaQ files)) " "))
    script = csaWriteLines(strcat(dir "/run.sh") lines)
    csaFlowSpawn("run" dir script 'csaFlowRunDone)
    csaFlowRunDir = dir
    printf("csaRunAnalysis: %s %s, top %s, clocks %L -> %s\n" csaBackend buildString(files " ") top clocks dir)
    dir))

procedure(csaFlowRunDone(job status)
  let((m)
    m = strcat(job->dir "/margins.tsv")
    when(and(equal(status 0) isFile(m))
      csaMarginLoad(m)
      when(and(csaWriteReview isFile(strcat(job->dir "/review.tsv")))
        printf("csa: highlights of pulses / clock tree: csaLoad(%L)\n" strcat(job->dir "/review.tsv"))))))
