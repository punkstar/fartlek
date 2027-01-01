# S-4 findings

Run on 1 January 2027 on the Mac mini: macOS 27.2.1 (26B131), Apple M6 with 12 cores, 24 GB of
memory, FileVault on. The steps were `look`, `prepare`, `setup`, a restart with
`fdesetup authrestart`, and `after-restart`, as in [README.md](README.md).

**A system service can run a Linux machine with Apple's Virtualization framework while nobody is
signed in.** libkrun is not needed.

**A mistake in the guest's script** ended its measurements after the disk. The guest's clock begins at
0, and the script could not count with that. So nothing below says anything about the network, or
about memory that a guest gives back. The script is corrected, and `again` asks those two questions.

"Observed" means that the output shows it. The raw output is not in the repository.

**1. From a service, with nobody signed in.** *Observed, for 9 minutes.* A service in launchd's system
domain, running as a hidden user that has never signed in, started its machine at boot. The framework
said that the machine runs after 361 ms, and the guest's first program spoke after 697 ms. Nobody was
at the screen for the first 7 minutes. Somebody signing in did not disturb it. *Unknown:* whether it
stays up for a day.

**2. Time and memory.** *Observed in part.* From the program's start to the guest's first line took 437
to 697 ms. That guest is Ubuntu's kernel and base files in memory, without systemd or Docker, so a real
image will take longer. A waiting machine of 2 GB held 390 MB. This guest keeps its 100 MB of files in
memory, which a real image would not. One that filled its memory held 1,856 MB, so its limit held.
Whether freed memory comes back is *unknown*.

**3. A disk.** *Observed on the Mac's own disk:* the guest found what was in a copy-on-write clone, and
wrote 512 MB in about half a second. *Unknown* for the external volume. It matters: the Mac's own disk had
35 GB free, less than one machine with a disk of 60 GB may use.

**4. The network.** *Unknown*, apart from this: macOS accepted a network made from a pair of sockets with
no entitlement but the one for virtualization, and the guest had its `eth0`.

**5. Processes.** *Observed.* A machine is a process of its own,
`com.apple.Virtualization.VirtualMachine`, which runs as the service's user and not as root. When the
service was killed with SIGKILL it was gone within 3 seconds. What stays are small helpers that macOS
starts for any user (`distnoted`, `lsd`, `cfprefsd`, `trustd`, `secd`, `containermanagerd`).

**6. Signing.** *Observed in part.* A bare program works, outside an application bundle, signed for this
Mac only with the hardened runtime and the entitlement `com.apple.security.virtualization`. *Unknown* for
one signed with a Developer ID and notarised.

**7. Limits.** *Observed once.* With a machine beside it that kept its 2 processors and its memory
full, a small build took 3.28 seconds in place of 2.57.

## Answers

- **The framework:** Apple's Virtualization framework. That an Apple engineer calls it "not daemon
  safe" stays a risk: a new version of macOS can break this, so a test on a real Mac has to go with it.
- **The arrangement:** a service in the system domain with `UserName`, `ProgramArguments` and
  `RunAtLoad`, and no other key that matters. The one entitlement above.
- **The guest has to set its clock.** It begins in 1970, and then no certificate is valid.
- **After a kill** nothing of the machine is left running. Its disk stays, and has to be deleted.

## Still open

| Open | Where |
|---|---|
| The network, and memory that is given back (2, 4) | `again` |
| The external volume (3) | `again`, once the program is allowed Full Disk Access |
| A day (1) | `after-restart`, a day later |
| Developer ID (6) | The first item that builds this |
