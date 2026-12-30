------------------------------ MODULE lifecycle ------------------------------
(***************************************************************************)
(* The life of one Fartlek runner.                                         *)
(*                                                                         *)
(* The model follows one runner through being added, started, stopped,     *)
(* repaired and removed, while the daemon may die at any step, GitHub may  *)
(* become unreachable, GitHub may forget the runner by itself, and several *)
(* clients may send requests at once.  Runners do not share state, so one  *)
(* runner is enough.                                                       *)
(*                                                                         *)
(* It checks the three properties named in specs/runners/spec.md:          *)
(*                                                                         *)
(*   OneService      a runner never has two services                       *)
(*   RemovedIsGone   a removed runner has no service and no directory      *)
(*   Gone            whatever was interrupted, a person who keeps trying   *)
(*                   to remove the runner succeeds                         *)
(*                                                                         *)
(* and one more that modelling showed was needed:                          *)
(*                                                                         *)
(*   NoSilentOrphan  a registration is left on GitHub only when the person *)
(*                   was told so                                           *)
(*                                                                         *)
(* Rule ids in comments (RUN-21, DMN-41) refer to the specs.               *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
    MaxCrashes,   \* how many times the daemon may die
    MaxOutages,   \* how many times GitHub may become unreachable
    MaxForgets,   \* how many times GitHub may drop the registration by itself
    MaxRegs       \* how many times the runner may be registered

VARIABLES
    \* The daemon's store.  It survives a crash.
    rec,          \* what the store says the runner is
    op,           \* the step of the operation in progress on the runner (DMN-42)
    mode,         \* how a removal in progress deals with GitHub
    thenRun,      \* whether an add in progress should end with the runner running
    serial,       \* counts registrations, so a request can say which one it means

    \* The daemon's memory.  It does not survive a crash.
    daemon,       \* "up" or "down"
    secret,       \* a registration or removal token is held for this operation (DMN-35)

    \* The machine.
    dir,          \* the runner's directory exists
    creds,        \* the directory holds a local registration
    services,     \* how many services the service manager has for the runner

    \* GitHub.
    github,       \* "up" or "down", as seen from this machine
    registered,   \* GitHub lists the runner
    leftBehind,   \* a person was told a registration may remain on GitHub (RUN-63)

    \* The client that is removing the runner.
    look,         \* what it last saw of the runner, on GitHub and in the daemon
    wantGone,     \* a person has decided to remove the runner and keeps trying

    \* Bounds, to keep the model finite.
    crashes, outages, forgets

vars == << rec, op, mode, thenRun, serial, daemon, secret, dir, creds, services,
           github, registered, leftBehind, look, wantGone,
           crashes, outages, forgets >>

RecStates == {"absent", "adding", "failed", "stopped", "running", "removing"}

OpStates == {"none",
             "add.unpack", "add.register", "add.creds", "add.service",
             "start", "stop",
             "rm.stop", "rm.dereg", "rm.dereg2", "rm.dir", "rm.record"}

Modes == {"none", "token", "confirmed", "local"}

NoLook == [valid |-> FALSE, gh |-> "up", reg |-> FALSE, creds |-> FALSE, serial |-> 0]

TypeOK ==
    /\ rec \in RecStates
    /\ op \in OpStates
    /\ mode \in Modes
    /\ thenRun \in BOOLEAN
    /\ serial \in 0..MaxRegs
    /\ daemon \in {"up", "down"}
    /\ secret \in BOOLEAN
    /\ dir \in BOOLEAN
    /\ creds \in BOOLEAN
    /\ services \in 0..2
    /\ github \in {"up", "down"}
    /\ registered \in BOOLEAN
    /\ leftBehind \in BOOLEAN
    /\ look \in [valid : BOOLEAN, gh : {"up", "down"}, reg : BOOLEAN,
                 creds : BOOLEAN, serial : 0..MaxRegs]
    /\ wantGone \in BOOLEAN
    /\ crashes \in 0..MaxCrashes
    /\ outages \in 0..MaxOutages
    /\ forgets \in 0..MaxForgets

Init ==
    /\ rec = "absent" /\ op = "none" /\ mode = "none" /\ thenRun = FALSE
    /\ serial = 0
    /\ daemon = "up" /\ secret = FALSE
    /\ dir = FALSE /\ creds = FALSE /\ services = 0
    /\ github = "up" /\ registered = FALSE /\ leftBehind = FALSE
    /\ look = NoLook /\ wantGone = FALSE
    /\ crashes = 0 /\ outages = 0 /\ forgets = 0

Up   == daemon = "up"
Idle == Up /\ op = "none"     \* no operation is in progress on the runner (DMN-41)

\* A step that makes sure something exists looks first and adds only what is
\* missing (RUN-44).  Written as an addition so that OneService means something.
EnsureService == IF services = 0 THEN services + 1 ELSE services

-----------------------------------------------------------------------------
(* Requests.  The daemon accepts one only when no operation is in progress *)
(* on the runner (DMN-41).  Any client may send these at any time until a  *)
(* person has decided the runner must go.                                  *)

\* `fartlek add`, and `fartlek repair` of a failed runner.  The client has just
\* fetched a registration token, so GitHub was reachable a moment ago.
ReqAdd ==
    /\ Idle /\ ~wantGone
    /\ rec \in {"absent", "failed"}
    /\ github = "up"
    /\ serial < MaxRegs
    /\ rec' = "adding" /\ op' = "add.unpack"
    /\ secret' = TRUE
    /\ serial' = serial + 1
    /\ thenRun' \in BOOLEAN
    /\ UNCHANGED << mode, daemon, dir, creds, services, github, registered,
                    leftBehind, look, wantGone, crashes, outages, forgets >>

ReqStart ==
    /\ Idle /\ ~wantGone
    /\ rec = "stopped"
    /\ op' = "start"
    /\ UNCHANGED << rec, mode, thenRun, serial, daemon, secret, dir, creds, services,
                    github, registered, leftBehind, look, wantGone,
                    crashes, outages, forgets >>

ReqStop ==
    /\ Idle /\ ~wantGone
    /\ rec = "running"
    /\ op' = "stop"
    /\ UNCHANGED << rec, mode, thenRun, serial, daemon, secret, dir, creds, services,
                    github, registered, leftBehind, look, wantGone,
                    crashes, outages, forgets >>

-----------------------------------------------------------------------------
(* Removing.  The daemon holds no GitHub credential (D-007), so the client *)
(* looks at GitHub, decides how the registration will be dealt with, and   *)
(* tells the daemon.                                                       *)

\* The client asks the daemon about the runner and asks GitHub whether it lists
\* it.  It looks again whenever what it saw may be out of date.
ClientLook ==
    /\ Idle
    /\ rec \in {"failed", "stopped", "running"}
    /\ \/ ~look.valid
       \/ look.serial # serial
       \/ look.gh # github
    /\ look' = [valid  |-> TRUE,
                gh     |-> github,
                reg    |-> (github = "up" /\ registered),
                creds  |-> creds,
                serial |-> serial]
    /\ UNCHANGED << rec, op, mode, thenRun, serial, daemon, secret, dir, creds,
                    services, github, registered, leftBehind, wantGone,
                    crashes, outages, forgets >>

\* GitHub lists the runner but the machine holds no local registration, so the
\* runner's own removal script cannot deregister it.  The client removes the
\* registration through GitHub's API instead (RUN-67).
ClientApiDelete ==
    /\ look.valid /\ look.gh = "up" /\ look.reg /\ ~look.creds
    /\ github = "up"
    /\ registered' = FALSE
    /\ look' = [look EXCEPT !.reg = FALSE]
    /\ UNCHANGED << rec, op, mode, thenRun, serial, daemon, secret, dir, creds,
                    services, github, leftBehind, wantGone,
                    crashes, outages, forgets >>

\* `fartlek rm`.  The request says which registration it means (RUN-68): if the
\* runner has been registered again since the client looked, the daemon refuses.
\*   token      the machine can deregister itself with a removal token (RUN-61)
\*   confirmed  the client saw that GitHub does not list the runner (RUN-62, RUN-67)
\*   local      `--local`: remove from this machine whatever GitHub holds (RUN-63)
ReqRemove(m) ==
    /\ Idle
    /\ rec \in {"failed", "stopped", "running"}
    /\ look.valid /\ look.serial = serial
    /\ \/ m = "token"     /\ look.gh = "up" /\ look.reg /\ look.creds
       \/ m = "confirmed" /\ look.gh = "up" /\ ~look.reg
       \/ m = "local"
    /\ op' = "rm.stop" /\ mode' = m
    /\ secret' = (m = "token")
    /\ look' = NoLook
    /\ UNCHANGED << rec, thenRun, serial, daemon, dir, creds, services, github,
                    registered, leftBehind, wantGone, crashes, outages, forgets >>

-----------------------------------------------------------------------------
(* The steps of an operation.  Each is recorded in the store, so a daemon  *)
(* that restarts knows where it was (DMN-42).                              *)

AddUnpack ==
    /\ Up /\ op = "add.unpack"
    /\ dir' = TRUE
    /\ op' = "add.register"
    /\ UNCHANGED << rec, mode, thenRun, serial, daemon, secret, creds, services,
                    github, registered, leftBehind, look, wantGone,
                    crashes, outages, forgets >>

\* GitHub accepts the registration.  The runner's name is now this runner's,
\* whatever was left behind under it before (RUN-22 with --replace).
AddRegisterOk ==
    /\ Up /\ op = "add.register" /\ secret
    /\ github = "up"
    /\ registered' = TRUE /\ leftBehind' = FALSE
    /\ op' = "add.creds"
    /\ UNCHANGED << rec, mode, thenRun, serial, daemon, secret, dir, creds,
                    services, github, look, wantGone, crashes, outages, forgets >>

\* GitHub refuses, or cannot be reached.  A new runner's directory is removed
\* (RUN-23); a repaired runner's directory may be kept.
AddRegisterFail ==
    /\ Up /\ op = "add.register" /\ secret
    /\ dir' \in {dir, FALSE}
    /\ creds' = (dir' /\ creds)
    /\ rec' = "failed" /\ op' = "none" /\ secret' = FALSE
    /\ UNCHANGED << mode, thenRun, serial, daemon, services, github, registered,
                    leftBehind, look, wantGone, crashes, outages, forgets >>

\* The local registration is written.  The token is no longer needed.
AddCreds ==
    /\ Up /\ op = "add.creds"
    /\ creds' = TRUE
    /\ secret' = FALSE
    /\ IF thenRun
          THEN op' = "add.service" /\ UNCHANGED rec
          ELSE op' = "none" /\ rec' = "stopped"
    /\ UNCHANGED << mode, thenRun, serial, daemon, dir, services, github,
                    registered, leftBehind, look, wantGone,
                    crashes, outages, forgets >>

AddService ==
    /\ Up /\ op = "add.service"
    /\ services' = EnsureService
    /\ rec' = "running" /\ op' = "none"
    /\ UNCHANGED << mode, thenRun, serial, daemon, secret, dir, creds, github,
                    registered, leftBehind, look, wantGone,
                    crashes, outages, forgets >>

StepStart ==
    /\ Up /\ op = "start"
    /\ services' = EnsureService
    /\ rec' = "running" /\ op' = "none"
    /\ UNCHANGED << mode, thenRun, serial, daemon, secret, dir, creds, github,
                    registered, leftBehind, look, wantGone,
                    crashes, outages, forgets >>

StepStop ==
    /\ Up /\ op = "stop"
    /\ services' = 0
    /\ rec' = "stopped" /\ op' = "none"
    /\ UNCHANGED << mode, thenRun, serial, daemon, secret, dir, creds, github,
                    registered, leftBehind, look, wantGone,
                    crashes, outages, forgets >>

\* Removal stops the runner first (RUN-60).  The record still says what the
\* runner was, so that a removal that has to give up leaves it as it was.
RmStop ==
    /\ Up /\ op = "rm.stop"
    /\ services' = 0
    /\ op' = "rm.dereg"
    /\ UNCHANGED << rec, mode, thenRun, serial, daemon, secret, dir, creds, github,
                    registered, leftBehind, look, wantGone,
                    crashes, outages, forgets >>

\* The runner's removal script deregisters it with the token.  If GitHub no
\* longer knows the runner, that is the same result (RUN-62).
RmDeregToken ==
    /\ Up /\ op = "rm.dereg" /\ mode = "token" /\ secret
    /\ github = "up"
    /\ registered' = FALSE
    /\ op' = "rm.dereg2"
    /\ UNCHANGED << rec, mode, thenRun, serial, daemon, secret, dir, creds,
                    services, github, leftBehind, look, wantGone,
                    crashes, outages, forgets >>

\* GitHub cannot be reached.  Removal gives up before deleting anything (RUN-63).
\* The record is unchanged, so the reconciler starts the runner again if it
\* should be running.
RmDeregAbort ==
    /\ Up /\ op = "rm.dereg" /\ mode = "token" /\ secret
    /\ github = "down"
    /\ op' = "none" /\ mode' = "none" /\ secret' = FALSE
    /\ UNCHANGED << rec, thenRun, serial, daemon, dir, creds, services, github,
                    registered, leftBehind, look, wantGone,
                    crashes, outages, forgets >>

\* Nothing to ask GitHub: the client confirmed the registration is gone, or the
\* person chose --local and is told what may remain.  From here removal cannot
\* go back.
RmDeregLocal ==
    /\ Up /\ op = "rm.dereg" /\ mode \in {"confirmed", "local"}
    /\ creds' = FALSE
    /\ leftBehind' = (IF mode = "local" THEN TRUE ELSE leftBehind)
    /\ rec' = "removing" /\ op' = "rm.dir"
    /\ UNCHANGED << mode, thenRun, serial, daemon, secret, dir, services, github,
                    registered, look, wantGone, crashes, outages, forgets >>

RmDereg2 ==
    /\ Up /\ op = "rm.dereg2"
    /\ creds' = FALSE
    /\ secret' = FALSE
    /\ rec' = "removing" /\ op' = "rm.dir"
    /\ UNCHANGED << mode, thenRun, serial, daemon, dir, services, github,
                    registered, leftBehind, look, wantGone,
                    crashes, outages, forgets >>

RmDir ==
    /\ Up /\ op = "rm.dir"
    /\ dir' = FALSE
    /\ op' = "rm.record"
    /\ UNCHANGED << rec, mode, thenRun, serial, daemon, secret, creds, services,
                    github, registered, leftBehind, look, wantGone,
                    crashes, outages, forgets >>

RmRecord ==
    /\ Up /\ op = "rm.record"
    /\ rec' = "absent" /\ op' = "none" /\ mode' = "none"
    /\ UNCHANGED << thenRun, serial, daemon, secret, dir, creds, services, github,
                    registered, leftBehind, look, wantGone,
                    crashes, outages, forgets >>

DaemonStep ==
    \/ AddUnpack \/ AddRegisterOk \/ AddRegisterFail \/ AddCreds \/ AddService
    \/ StepStart \/ StepStop
    \/ RmStop \/ RmDeregToken \/ RmDeregAbort \/ RmDeregLocal \/ RmDereg2
    \/ RmDir \/ RmRecord

-----------------------------------------------------------------------------
(* Reconciling (RUN-40).  It counts as an operation on the runner, so it   *)
(* never acts while another operation is in progress (RUN-45).  Without    *)
(* that, it would start a runner again in the middle of its removal.       *)

RecStart ==
    /\ Idle
    /\ rec = "running" /\ services = 0 /\ creds
    /\ services' = EnsureService
    /\ UNCHANGED << rec, op, mode, thenRun, serial, daemon, secret, dir, creds,
                    github, registered, leftBehind, look, wantGone,
                    crashes, outages, forgets >>

RecStopStray ==
    /\ Idle
    /\ rec \in {"absent", "stopped", "failed"} /\ services > 0
    /\ services' = 0
    /\ UNCHANGED << rec, op, mode, thenRun, serial, daemon, secret, dir, creds,
                    github, registered, leftBehind, look, wantGone,
                    crashes, outages, forgets >>

\* A running runner that GitHub no longer lists cannot connect.  The daemon
\* sees it fail and marks it (RUN-42).
RecLost ==
    /\ Idle
    /\ rec = "running" /\ ~registered
    /\ rec' = "failed"
    /\ services' = 0
    /\ UNCHANGED << op, mode, thenRun, serial, daemon, secret, dir, creds, github,
                    registered, leftBehind, look, wantGone,
                    crashes, outages, forgets >>

Reconcile == RecStart \/ RecStopStray \/ RecLost

-----------------------------------------------------------------------------
(* The daemon dies and comes back.                                         *)

\* Everything in memory is lost, including a token.  The step that was in
\* flight may have taken effect without being recorded: a registration may or
\* may not have reached the disk, and a service may or may not have been made.
\* The restarted daemon runs that step again, which is why every step must
\* look before it acts (RUN-44).
Crash ==
    /\ Up /\ crashes < MaxCrashes
    /\ daemon' = "down"
    /\ secret' = FALSE
    /\ crashes' = crashes + 1
    /\ creds' \in (IF op = "add.creds" THEN {creds, TRUE} ELSE {creds})
    /\ services' \in (IF op \in {"add.service", "start"}
                         THEN {services, EnsureService}
                         ELSE {services})
    /\ UNCHANGED << rec, op, mode, thenRun, serial, dir, github,
                    registered, leftBehind, look, wantGone, outages, forgets >>

\* On restart the daemon reads the operation's record.  An operation that still
\* needed its token cannot continue (DMN-43): an add is marked failed, and a
\* removal that had deleted nothing is dropped.  Anything else carries on.
Restart ==
    /\ daemon = "down"
    /\ daemon' = "up"
    /\ CASE op \in {"add.unpack", "add.register", "add.creds"} ->
              /\ rec' = "failed" /\ op' = "none"
              /\ UNCHANGED mode
         [] op \in {"rm.stop", "rm.dereg"} /\ mode = "token" ->
              /\ op' = "none" /\ mode' = "none"
              /\ UNCHANGED rec
         [] OTHER ->
              UNCHANGED << rec, op, mode >>
    /\ UNCHANGED << thenRun, serial, secret, dir, creds, services, github,
                    registered, leftBehind, look, wantGone,
                    crashes, outages, forgets >>

-----------------------------------------------------------------------------
(* The world outside.                                                      *)

GithubDown ==
    /\ github = "up" /\ outages < MaxOutages
    /\ github' = "down"
    /\ outages' = outages + 1
    /\ UNCHANGED << rec, op, mode, thenRun, serial, daemon, secret, dir, creds,
                    services, registered, leftBehind, look, wantGone,
                    crashes, forgets >>

GithubUp ==
    /\ github = "down"
    /\ github' = "up"
    /\ UNCHANGED << rec, op, mode, thenRun, serial, daemon, secret, dir, creds,
                    services, registered, leftBehind, look, wantGone,
                    crashes, outages, forgets >>

\* GitHub drops a runner that has been offline too long, or someone deletes it
\* on GitHub's website.
GithubForgets ==
    /\ registered /\ forgets < MaxForgets
    /\ registered' = FALSE
    /\ forgets' = forgets + 1
    /\ UNCHANGED << rec, op, mode, thenRun, serial, daemon, secret, dir, creds,
                    services, github, leftBehind, look, wantGone,
                    crashes, outages >>

\* A person decides the runner must go.  From here nobody adds, starts, stops
\* or repairs it, and the removing client keeps trying.
Decide ==
    /\ ~wantGone /\ rec # "absent"
    /\ wantGone' = TRUE
    /\ UNCHANGED << rec, op, mode, thenRun, serial, daemon, secret, dir, creds,
                    services, github, registered, leftBehind, look,
                    crashes, outages, forgets >>

-----------------------------------------------------------------------------

Next ==
    \/ ReqAdd \/ ReqStart \/ ReqStop
    \/ ClientLook \/ ClientApiDelete
    \/ \E m \in {"token", "confirmed", "local"} : ReqRemove(m)
    \/ DaemonStep
    \/ Reconcile
    \/ Crash \/ Restart
    \/ GithubDown \/ GithubUp \/ GithubForgets
    \/ Decide

\* What "keeps trying" means: the daemon makes progress and comes back after a
\* crash, GitHub comes back after an outage, and once a person has decided, the
\* client goes on looking and asking.  The client is never obliged to use
\* --local.
Fairness ==
    /\ WF_vars(DaemonStep)
    /\ WF_vars(Restart)
    /\ WF_vars(GithubUp)
    /\ WF_vars(wantGone /\ ClientLook)
    /\ WF_vars(wantGone /\ ClientApiDelete)
    /\ WF_vars(wantGone /\ (ReqRemove("token") \/ ReqRemove("confirmed")))

Spec == Init /\ [][Next]_vars /\ Fairness

-----------------------------------------------------------------------------
(* What must always be true.                                               *)

\* A runner never has two services.
OneService == services <= 1

\* A removed runner has no service, no directory and no local registration.
RemovedIsGone == rec = "absent" => (services = 0 /\ ~dir /\ ~creds)

\* A registration is left on GitHub only when the person was told so.
NoSilentOrphan == (rec = "absent" /\ registered) => leftBehind

\* A local registration lives in the runner's directory.
CredsNeedDir == creds => dir

\* A token is held only while an operation needs it (DMN-35).
SecretOnlyInOperation == secret => op # "none"

\* A removal past the point of no return always has its record of where it was.
RemovingHasRecord == rec = "removing" => op \in {"rm.dir", "rm.record"}

(* What must eventually happen.                                            *)

\* Whatever was interrupted, a person who keeps trying to remove the runner
\* succeeds.
Gone == wantGone ~> (rec = "absent")

=============================================================================
