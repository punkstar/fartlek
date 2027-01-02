# S-4 findings

Run on 1 January 2027 on the Mac mini: macOS 27.2.1 (26B131), Apple M6 with 12 cores, 24 GB of
memory, FileVault on. The steps were `look`, `prepare`, `setup`, a restart with
`fdesetup authrestart`, and `after-restart`, as in [README.md](README.md).

**A system service can run a Linux machine with Apple's Virtualization framework while nobody is
signed in.** libkrun is not needed.

The first run said nothing about the network or about memory that a guest gives back, because of a
mistake in the guest's script. `again` asked those, and about the external volume, two and a half hours later.

"Observed" means that the output shows it. The raw output is not in the repository.

**1. From a service, with nobody signed in.** *Observed, for two and a half hours.* A service in launchd's system
domain, running as a hidden user that has never signed in, started its machine at boot. The framework
said that the machine runs after 361 ms, and the guest's first program spoke after 697 ms. Nobody was
at the screen for the first 7 minutes. Somebody signing in did not disturb it, and it was
still there two and a half hours later. *Unknown:* whether it stays up for a day.

**2. Time and memory.** *Observed.* From the program's start to the guest's first line took 437
to 697 ms. That guest is Ubuntu's kernel and base files in memory, without systemd or Docker, so a real
image will take longer. A waiting machine of 2 GB held 390 MB. This guest keeps its 100 MB of files in
memory, which a real image would not. One that filled its memory held 1,856 MB, so its limit held.
**Memory that the guest frees does not come back:** a machine held 1,466 MB with a file of 600 MB in memory,
and still 1,466 MB some 8 seconds after the guest had deleted it. It comes back when the machine ends.

**3. A disk.** *Observed, also on the external volume.* The guest found what was in a copy-on-write clone.
It wrote 512 MB in 262 ms on the Mac's own disk and in 496 ms on the external volume, where macOS lets
it only if the program has Full Disk Access. That was asked for beforehand, and a run without it was not
made. macOS opens the disk from a process of its own (5), and allowing the program was enough. The Mac's
own disk had 35 GB free, so the external volume is where the disks belong.

**4. The network.** *Observed.* A pair of sockets works with no entitlement but the one for virtualization.
The guest reached nothing: not its gateway, not an address on the internet, and not port 22 of the Mac, which
did answer the Mac itself. It sent 300,000 packets, 420 MB, in 731 ms, and all of them arrived at the other end,
which is about 4.6 Gbit/s. That end only counted them. A gateway that passes them on will be slower.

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
- **Limits are set for the worst case.** A machine keeps what it once took until it ends, so a new one for
  each job also gives the Mac its memory back.
- **The guest has to set its clock.** It begins in 1970, and then no certificate is valid.
- **After a kill** nothing of the machine is left running. Its disk stays, and has to be deleted.

## Still open

| Open | Where |
|---|---|
| Longer than a day (1). On 2 January the machine's process had run for 24 hours and 31 minutes ([S-5](../S-5/findings.md)) | In use |
| Developer ID (6) | The first item that builds this |
