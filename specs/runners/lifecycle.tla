------------------------------ MODULE lifecycle ------------------------------
(***************************************************************************)
(* The life of one Fartlek runner.                                         *)
(*                                                                         *)
(* The model follows one runner through being added, started, stopped,     *)
(* repaired and removed, while the daemon may die at any step, GitHub may  *)
(* become unreachable, GitHub may forget the runner by itself, another     *)
(* machine may register a runner under the same name, and several clients  *)
(* may send requests at once.  Runners do not share state, so one runner   *)
(* is enough.                                                              *)
(*                                                                         *)
(* It checks the three properties named in specs/runners/spec.md:          *)
(*                                                                         *)
(*   OneService      a runner never has two services                       *)
(*   RemovedIsGone   a removed runner has no service and no directory      *)
(*   Gone            whatever was interrupted, a person who keeps trying   *)
(*                   to remove the runner succeeds                         *)
(*                                                                         *)
(* and two more that modelling and building showed were needed:            *)
(*                                                                         *)
(*   NoSilentOrphan    a registration is left on GitHub only when the      *)
(*                     person was told so                                  *)
(*   ForeignUntouched  another machine's registration under the same name  *)
(*                     is never removed unless the person asked for the    *)
(*                     name to be taken                                    *)
(*                                                                         *)
(* Rule ids in comments (RUN-26, DMN-41) refer to the specs.               *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
    MaxCrashes,   \* how many times the daemon may die
    MaxOutages,   \* how many times GitHub may become unreachable
    MaxForgets,   \* how many times GitHub may drop the registration by itself
    MaxRegs,      \* how many times the runner may be registered
    MaxForeign    \* how many times another machine may take the runner's name

VARIABLES
    \* The daemon's store.  It survives a crash.
    rec,          \* what the store says the runner is
    op,           \* the step of the operation in progress on the runner (DMN-42)
    mode,         \* how a removal in progress stands with GitHub
    thenRun,      \* whether an add in progress should end with the runner running
    replace,      \* whether an add in progress may take the name from another machine
    serial,       \* counts registrations, so a request can say which one it means

    \* The daemon's memory.  It does not survive a crash.
    daemon,       \* "up" or "down"
    secret,       \* a registration token is held for this operation (DMN-35)

    \* The machine.
    dir,          \* the runner's directory exists
    creds,        \* the directory holds a local registration
    services,     \* how many services the service manager has for the runner

    \* GitHub.
    github,       \* "up" or "down", as seen from this machine
    registered,   \* GitHub lists this runner's registration, which carries its mark (RUN-26)
    leftBehind,   \* a person was told a registration may remain on GitHub (RUN-63)
    foreign,      \* GitHub lists a runner under the same name without this runner's mark
    foreignHarmed,\* that one was removed though nobody asked for the name to be taken

    \* The client that is removing the runner.
    look,         \* what it last saw of the runner, on GitHub and in the daemon
    wantGone,     \* a person has decided to remove the runner and keeps trying

    \* Bounds, to keep the model finite.
    crashes, outages, forgets, foreigns

store   == << rec, op, mode, thenRun, replace, serial >>
memory  == << daemon, secret >>
machine == << dir, creds, services >>
hub     == << github, registered, leftBehind, foreign, foreignHarmed >>
client  == << look, wantGone >>
bounds  == << crashes, outages, forgets, foreigns >>
vars    == << store, memory, machine, hub, client, bounds >>

RecStates == {"absent", "adding", "failed", "stopped", "running", "removing"}

OpStates == {"none",
             "add.unpack", "add.register", "add.creds", "add.service",
             "start", "stop",
             "rm.stop", "rm.dir", "rm.record"}

AddSteps == {"add.unpack", "add.register", "add.creds", "add.service"}
RmSteps  == {"rm.stop", "rm.dir", "rm.record"}

Modes == {"none", "confirmed", "local"}

NoLook == [valid |-> FALSE, gh |-> "up", reg |-> FALSE, creds |-> FALSE, serial |-> 0]

\* How the client tells this runner's registration from another machine's.  It
\* goes by the mark every registration carries (RUN-26, RUN-96), never by the
\* name alone.  Setting this to TRUE models going by name, and
\* ForeignUntouched then fails.
MatchByName == FALSE

\* What the client takes to be this runner's registration when it looks.
Listed == registered \/ (MatchByName /\ foreign)

TypeOK ==
    /\ rec \in RecStates
    /\ op \in OpStates
    /\ mode \in Modes
    /\ thenRun \in BOOLEAN
    /\ replace \in BOOLEAN
    /\ serial \in 0..MaxRegs
    /\ daemon \in {"up", "down"}
    /\ secret \in BOOLEAN
    /\ dir \in BOOLEAN
    /\ creds \in BOOLEAN
    /\ services \in 0..2
    /\ github \in {"up", "down"}
    /\ registered \in BOOLEAN
    /\ leftBehind \in BOOLEAN
    /\ foreign \in BOOLEAN
    /\ foreignHarmed \in BOOLEAN
    /\ look \in [valid : BOOLEAN, gh : {"up", "down"}, reg : BOOLEAN,
                 creds : BOOLEAN, serial : 0..MaxRegs]
    /\ wantGone \in BOOLEAN
    /\ crashes \in 0..MaxCrashes
    /\ outages \in 0..MaxOutages
    /\ forgets \in 0..MaxForgets
    /\ foreigns \in 0..MaxForeign

Init ==
    /\ rec = "absent" /\ op = "none" /\ mode = "none"
    /\ thenRun = FALSE /\ replace = FALSE /\ serial = 0
    /\ daemon = "up" /\ secret = FALSE
    /\ dir = FALSE /\ creds = FALSE /\ services = 0
    /\ github = "up" /\ registered = FALSE /\ leftBehind = FALSE
    /\ foreign = FALSE /\ foreignHarmed = FALSE
    /\ look = NoLook /\ wantGone = FALSE
    /\ crashes = 0 /\ outages = 0 /\ forgets = 0 /\ foreigns = 0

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
\* fetched a registration token, so GitHub was reachable a moment ago.  The
\* person may or may not have said the name can be taken from whatever holds it.
\*
\* A new runner gets a new mark (RUN-26).  A registration that an earlier runner
\* of the same name left on GitHub carries the old mark, so to the new runner it
\* is as much a stranger as another machine's.
ReqAdd ==
    /\ Idle /\ ~wantGone
    /\ rec \in {"absent", "failed"}
    /\ github = "up"
    /\ serial < MaxRegs
    /\ rec' = "adding" /\ op' = "add.unpack"
    /\ secret' = TRUE
    /\ serial' = serial + 1
    /\ thenRun' \in BOOLEAN
    /\ replace' \in BOOLEAN
    /\ IF rec = "absent" /\ registered
          THEN registered' = FALSE /\ foreign' = TRUE
          ELSE UNCHANGED << registered, foreign >>
    /\ UNCHANGED << mode, daemon, machine, github, leftBehind, foreignHarmed,
                    client, bounds >>

\* `fartlek repair` of a runner that has not failed.  It is taken only when the
\* runner's directory was given to another user id than its account's user has
\* now (RUN-49).  The model does not have user ids, so here it may happen to any
\* runner that is stopped or running.  The runner ends as it was meant to be.
ReqRepair ==
    /\ Idle /\ ~wantGone
    /\ rec \in {"stopped", "running"}
    /\ github = "up"
    /\ serial < MaxRegs
    /\ rec' = "adding" /\ op' = "add.unpack"
    /\ secret' = TRUE
    /\ serial' = serial + 1
    /\ thenRun' = (rec = "running")
    /\ replace' \in BOOLEAN
    /\ UNCHANGED << mode, daemon, machine, hub, client, bounds >>

ReqStart ==
    /\ Idle /\ ~wantGone
    /\ rec = "stopped"
    /\ op' = "start"
    /\ UNCHANGED << rec, mode, thenRun, replace, serial, memory, machine, hub,
                    client, bounds >>

ReqStop ==
    /\ Idle /\ ~wantGone
    /\ rec = "running"
    /\ op' = "stop"
    /\ UNCHANGED << rec, mode, thenRun, replace, serial, memory, machine, hub,
                    client, bounds >>

-----------------------------------------------------------------------------
(* Removing.  The daemon holds no GitHub credential (D-007) and is never   *)
(* given one for removal (RUN-95), so the client deals with GitHub first   *)
(* and then tells the daemon to remove the rest.                           *)

\* The client asks the daemon about the runner and asks GitHub whether it lists
\* the runner's registration.  It looks again whenever what it saw may be out
\* of date.
ClientLook ==
    /\ Idle
    /\ rec \in {"failed", "stopped", "running"}
    /\ \/ ~look.valid
       \/ look.serial # serial
       \/ look.gh # github
    /\ look' = [valid  |-> TRUE,
                gh     |-> github,
                reg    |-> (github = "up" /\ Listed),
                creds  |-> creds,
                serial |-> serial]
    /\ UNCHANGED << store, memory, machine, hub, wantGone, bounds >>

\* The client removes the registration through GitHub's API (RUN-95).  This is
\* the point after which a removal cannot go back (RUN-97).  If the client goes
\* by name and not by the mark, what it removes may be another machine's.
ClientApiDelete ==
    /\ look.valid /\ look.gh = "up" /\ look.reg
    /\ github = "up"
    /\ registered' = FALSE
    /\ foreign' = (IF MatchByName /\ ~registered THEN FALSE ELSE foreign)
    /\ foreignHarmed' = (foreignHarmed \/ (MatchByName /\ ~registered /\ foreign))
    /\ look' = [look EXCEPT !.reg = FALSE]
    /\ UNCHANGED << store, memory, machine, github, leftBehind, wantGone, bounds >>

\* `fartlek rm`.  The request says which registration it means (RUN-68): if the
\* runner has been registered again since the client looked, the daemon refuses.
\*   confirmed  the client saw that GitHub does not list the registration,
\*              because it removed it or because GitHub had dropped it (RUN-62)
\*   local      `--local`: remove from this machine whatever GitHub holds.  The
\*              person is told what may remain before anything can prevent it
\*              from being said (RUN-63)
\* Once the daemon accepts, the record says the runner is being removed, and
\* nothing leads back (RUN-97).
ReqRemove(m) ==
    /\ Idle
    /\ rec \in {"failed", "stopped", "running"}
    /\ look.valid /\ look.serial = serial
    /\ \/ m = "confirmed" /\ look.gh = "up" /\ ~look.reg
       \/ m = "local"
    /\ rec' = "removing" /\ op' = "rm.stop" /\ mode' = m
    /\ leftBehind' = (leftBehind \/ m = "local")
    /\ look' = NoLook
    /\ UNCHANGED << thenRun, replace, serial, memory, machine, github, registered,
                    foreign, foreignHarmed, wantGone, bounds >>

-----------------------------------------------------------------------------
(* The steps of an operation.  Each is recorded in the store, so a daemon  *)
(* that restarts knows where it was (DMN-42).                              *)

\* The directory is made, or made anew.  A repair first removes a service that
\* is in the way, so that nothing runs in the directory while it is emptied
\* (RUN-29, RUN-49).  A new runner has none: RemovedIsGone says so.
AddUnpack ==
    /\ Up /\ op = "add.unpack"
    /\ dir' = TRUE
    /\ services' = 0
    /\ op' = "add.register"
    /\ UNCHANGED << rec, mode, thenRun, replace, serial, memory, creds,
                    hub, client, bounds >>

\* GitHub accepts the registration.  If something else holds the name, GitHub
\* accepts only when its runner is told to replace what is there, and Fartlek
\* tells it so only when the person said the name may be taken (RUN-22, RUN-28).
AddRegisterOk ==
    /\ Up /\ op = "add.register" /\ secret
    /\ github = "up"
    /\ ~foreign \/ replace
    /\ registered' = TRUE /\ leftBehind' = FALSE /\ foreign' = FALSE
    /\ foreignHarmed' = (foreignHarmed \/ (foreign /\ ~replace))
    /\ op' = "add.creds"
    /\ UNCHANGED << rec, mode, thenRun, replace, serial, memory, machine, github,
                    client, bounds >>

\* GitHub refuses, or cannot be reached.  A new runner's directory is removed
\* (RUN-23); a repaired runner's directory may be kept.
AddRegisterFail ==
    /\ Up /\ op = "add.register" /\ secret
    /\ dir' \in {dir, FALSE}
    /\ creds' = (dir' /\ creds)
    /\ rec' = "failed" /\ op' = "none" /\ secret' = FALSE
    /\ UNCHANGED << mode, thenRun, replace, serial, daemon, services, hub, client,
                    bounds >>

\* The local registration is written.  The token is no longer needed.
AddCreds ==
    /\ Up /\ op = "add.creds"
    /\ creds' = TRUE
    /\ secret' = FALSE
    /\ IF thenRun
          THEN op' = "add.service" /\ UNCHANGED rec
          ELSE op' = "none" /\ rec' = "stopped"
    /\ UNCHANGED << mode, thenRun, replace, serial, daemon, dir, services, hub,
                    client, bounds >>

AddService ==
    /\ Up /\ op = "add.service"
    /\ services' = EnsureService
    /\ rec' = "running" /\ op' = "none"
    /\ UNCHANGED << mode, thenRun, replace, serial, memory, dir, creds, hub,
                    client, bounds >>

StepStart ==
    /\ Up /\ op = "start"
    /\ services' = EnsureService
    /\ rec' = "running" /\ op' = "none"
    /\ UNCHANGED << mode, thenRun, replace, serial, memory, dir, creds, hub,
                    client, bounds >>

StepStop ==
    /\ Up /\ op = "stop"
    /\ services' = 0
    /\ rec' = "stopped" /\ op' = "none"
    /\ UNCHANGED << mode, thenRun, replace, serial, memory, dir, creds, hub,
                    client, bounds >>

\* Removal on the machine: stop the runner and delete its service, delete its
\* directory with the local registration in it, delete its record (RUN-94).
\* None of these needs GitHub or a token, so each can be run again after a
\* crash.
RmStop ==
    /\ Up /\ op = "rm.stop"
    /\ services' = 0
    /\ op' = "rm.dir"
    /\ UNCHANGED << rec, mode, thenRun, replace, serial, memory, dir, creds, hub,
                    client, bounds >>

RmDir ==
    /\ Up /\ op = "rm.dir"
    /\ dir' = FALSE /\ creds' = FALSE
    /\ op' = "rm.record"
    /\ UNCHANGED << rec, mode, thenRun, replace, serial, memory, services, hub,
                    client, bounds >>

RmRecord ==
    /\ Up /\ op = "rm.record"
    /\ rec' = "absent" /\ op' = "none" /\ mode' = "none"
    /\ UNCHANGED << thenRun, replace, serial, memory, machine, hub, client,
                    bounds >>

DaemonStep ==
    \/ AddUnpack \/ AddRegisterOk \/ AddRegisterFail \/ AddCreds \/ AddService
    \/ StepStart \/ StepStop
    \/ RmStop \/ RmDir \/ RmRecord

-----------------------------------------------------------------------------
(* Reconciling (RUN-40).  It counts as an operation on the runner, so it   *)
(* never acts while another operation is in progress (RUN-45).             *)

RecStart ==
    /\ Idle
    /\ rec = "running" /\ services = 0 /\ creds
    /\ services' = EnsureService
    /\ UNCHANGED << store, memory, dir, creds, hub, client, bounds >>

RecStopStray ==
    /\ Idle
    /\ rec \in {"absent", "stopped", "failed"} /\ services > 0
    /\ services' = 0
    /\ UNCHANGED << store, memory, dir, creds, hub, client, bounds >>

\* A running runner that GitHub no longer lists cannot connect.  GitHub's
\* runner says so, may delete its own local registration, and ends.  The
\* daemon sees it and marks the runner (RUN-42).
RecLost ==
    /\ Idle
    /\ rec = "running" /\ ~registered
    /\ rec' = "failed"
    /\ services' = 0
    /\ creds' \in {creds, FALSE}
    /\ UNCHANGED << op, mode, thenRun, replace, serial, memory, dir, hub, client,
                    bounds >>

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
    /\ UNCHANGED << store, dir, hub, client, outages, forgets, foreigns >>

\* On restart the daemon reads the operation's record.  An add that still
\* needed its token cannot continue (DMN-43) and is marked failed (RUN-27).
\* Anything else carries on: a removal needs no token.
Restart ==
    /\ daemon = "down"
    /\ daemon' = "up"
    /\ IF op \in {"add.unpack", "add.register", "add.creds"}
          THEN rec' = "failed" /\ op' = "none"
          ELSE UNCHANGED << rec, op >>
    /\ UNCHANGED << mode, thenRun, replace, serial, secret, machine, hub, client,
                    bounds >>

-----------------------------------------------------------------------------
(* The world outside.                                                      *)

GithubDown ==
    /\ github = "up" /\ outages < MaxOutages
    /\ github' = "down"
    /\ outages' = outages + 1
    /\ UNCHANGED << store, memory, machine, registered, leftBehind, foreign,
                    foreignHarmed, client, crashes, forgets, foreigns >>

GithubUp ==
    /\ github = "down"
    /\ github' = "up"
    /\ UNCHANGED << store, memory, machine, registered, leftBehind, foreign,
                    foreignHarmed, client, bounds >>

\* GitHub drops a runner that has been offline too long, or someone deletes it
\* on GitHub's website.
GithubForgets ==
    /\ registered /\ forgets < MaxForgets
    /\ registered' = FALSE
    /\ forgets' = forgets + 1
    /\ UNCHANGED << store, memory, machine, github, leftBehind, foreign,
                    foreignHarmed, client, crashes, outages, foreigns >>

\* Another machine registers a runner under this runner's name.  GitHub keeps
\* names unique within a target, so it can do so only while ours is not listed.
ForeignAppears ==
    /\ ~registered /\ ~foreign /\ foreigns < MaxForeign
    /\ foreign' = TRUE
    /\ foreigns' = foreigns + 1
    /\ UNCHANGED << store, memory, machine, github, registered, leftBehind,
                    foreignHarmed, client, crashes, outages, forgets >>

ForeignLeaves ==
    /\ foreign
    /\ foreign' = FALSE
    /\ UNCHANGED << store, memory, machine, github, registered, leftBehind,
                    foreignHarmed, client, bounds >>

\* A person decides the runner must go.  From here nobody adds, starts, stops
\* or repairs it, and the removing client keeps trying.
Decide ==
    /\ ~wantGone /\ rec # "absent"
    /\ wantGone' = TRUE
    /\ UNCHANGED << store, memory, machine, hub, look, bounds >>

-----------------------------------------------------------------------------

Next ==
    \/ ReqAdd \/ ReqRepair \/ ReqStart \/ ReqStop
    \/ ClientLook \/ ClientApiDelete
    \/ \E m \in {"confirmed", "local"} : ReqRemove(m)
    \/ DaemonStep
    \/ Reconcile
    \/ Crash \/ Restart
    \/ GithubDown \/ GithubUp \/ GithubForgets
    \/ ForeignAppears \/ ForeignLeaves
    \/ Decide

\* What "keeps trying" means: the daemon makes progress and comes back after a
\* crash, GitHub comes back after an outage, and once a person has decided, the
\* client goes on looking, removing the registration and asking.  The client is
\* never obliged to use --local.
Fairness ==
    /\ WF_vars(DaemonStep)
    /\ WF_vars(Restart)
    /\ WF_vars(GithubUp)
    /\ WF_vars(wantGone /\ ClientLook)
    /\ WF_vars(wantGone /\ ClientApiDelete)
    /\ WF_vars(wantGone /\ ReqRemove("confirmed"))

Spec == Init /\ [][Next]_vars /\ Fairness

-----------------------------------------------------------------------------
(* What must always be true.                                               *)

\* A runner never has two services.
OneService == services <= 1

\* A removed runner has no service, no directory and no local registration.
RemovedIsGone == rec = "absent" => (services = 0 /\ ~dir /\ ~creds)

\* A registration is left on GitHub only when the person was told so.
NoSilentOrphan == (rec = "absent" /\ registered) => leftBehind

\* Another machine's registration is never removed unless the person asked for
\* the name to be taken.
ForeignUntouched == ~foreignHarmed

\* GitHub keeps names unique within a target.
NamesUnique == ~(registered /\ foreign)

\* A local registration lives in the runner's directory.
CredsNeedDir == creds => dir

\* A token is held only while an add needs it (DMN-35).  Nothing else ever
\* holds one (RUN-95).
SecretOnlyWhileAdding == secret => op \in {"add.unpack", "add.register", "add.creds"}

\* A removal always has its record of where it was.
RemovingHasRecord == rec = "removing" <=> op \in RmSteps

(* What must eventually happen.                                            *)

\* Whatever was interrupted, a person who keeps trying to remove the runner
\* succeeds.
Gone == wantGone ~> (rec = "absent")

=============================================================================
