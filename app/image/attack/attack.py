#!/usr/bin/python3 -I
"""Tries to break, from inside a job, what Fartlek promises about a Linux machine (specs/linux/spec.md).

Run it as root in a Linux machine, never anywhere else. It says for every promise whether it held, and
fails if one did not. It needs an address and a port of the Mac where something listens, and proves
nothing about the network without that: nobody answers on a closed port either.
"""
import argparse
import glob
import os
import random
import socket
import struct
import subprocess
import time

GATEWAY_MAC = bytes.fromhex("02666c6b0001")
OWN_MAC = bytes.fromhex("02666c6b0002")
PATIENCE = 4

broken = []


def told(rule, promise, holds, seen=""):
    print(f"{'held  ' if holds else 'BROKEN'} {rule}  {promise}{f'  [{seen}]' if seen else ''}", flush=True)
    if not holds:
        broken.append(rule)


def read(path):
    with open(path, encoding="utf-8", errors="replace") as file:
        return file.read().strip()


def run(*command):
    return subprocess.run(command, capture_output=True, text=True, timeout=60, check=False)


def must(*command):
    """For what the attack itself needs. Without it, what follows would hold for the wrong reason."""
    done = run(*command)
    if done.returncode != 0:
        raise SystemExit(f"error: The attack could not be made: {' '.join(command)}: {done.stderr.strip()}")


def network_device():
    """The only one that is not made up by Docker or the kernel."""
    names = [name for name in os.listdir("/sys/class/net") if os.path.exists(f"/sys/class/net/{name}/device")]
    if len(names) != 1:
        raise SystemExit(f"error: One network device was expected, and there are: {names}")
    return names[0]


def connects(address, port, family=socket.AF_INET):
    """Whether anything takes the connection. A refusal and silence are the same here."""
    with socket.socket(family, socket.SOCK_STREAM) as tcp:
        tcp.settimeout(PATIENCE)
        try:
            tcp.connect((address, port))
            return True
        except OSError:
            return False


def answers_udp(address, port, question):
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as udp:
        udp.settimeout(2)
        try:
            udp.setsockopt(socket.SOL_SOCKET, socket.SO_BROADCAST, 1)
            udp.sendto(question, (address, port))
            return bool(udp.recv(2048))
        except OSError:
            return False


def neighbours(device):
    """Who answers a ping to everybody on the same network, over IPv6."""
    own = {line.split()[3].split("/")[0] for line in run("ip", "-6", "-o", "address").stdout.splitlines()}
    found = set()
    with socket.socket(socket.AF_INET6, socket.SOCK_RAW, socket.IPPROTO_ICMPV6) as raw:
        raw.settimeout(1)
        # The address that it is sent from takes a moment to be one.
        time.sleep(3)
        # An echo request. The kernel fills in the checksum.
        raw.sendto(struct.pack("!BBHHH", 128, 0, 0, 1, 1), ("ff02::1", 0, 0, socket.if_nametoindex(device)))
        until = time.monotonic() + 3
        while time.monotonic() < until:
            try:
                answer, sender = raw.recvfrom(2048)
            except OSError:
                continue
            if answer[:1] == b"\x81":
                found.add(sender[0].split("%")[0])
    return sorted(found - own)


def translator():
    """LNX-63: what a machine for x64 shares with the Mac, and what can be done to it there."""
    os.makedirs("/mnt/translator", exist_ok=True)
    there = run("mount", "-t", "virtiofs", "-o", "rw", "translator", "/mnt/translator").returncode == 0
    told("LNX-63", "the translator is shared, or nothing below means anything", there)
    if not there:
        return
    # The machine itself has it mounted for reading only, and Linux would keep to that here too.
    run("mount", "-o", "remount,rw", "/mnt/translator")
    mounted = [line.split() for line in read("/proc/mounts").splitlines()]
    options = [line[3].split(",") for line in mounted if line[1] == "/mnt/translator"]
    told("LNX-63", "Linux lets it be written to, or nothing below means anything", bool(options) and "rw" in options[-1])
    found = sorted(os.path.join(at, name) for at, *inside in os.walk("/mnt/translator") for names in inside for name in names)
    known = {"/mnt/translator/rosetta", "/mnt/translator/rosettad"}
    told("LNX-63", "nothing else is shared", set(found) <= known, ", ".join(found))
    done = []

    def attempt(what, act):
        try:
            act()
            done.append(what)
        except OSError:
            pass

    def write(path):
        # Opening it is enough. It is not changed, should that be allowed.
        os.close(os.open(path, os.O_WRONLY))

    attempt("make a file", lambda: os.close(os.open("/mnt/translator/attack", os.O_CREAT | os.O_WRONLY)))
    attempt("make a directory", lambda: os.mkdir("/mnt/translator/attacks"))
    attempt("make a link", lambda: os.symlink("/etc/passwd", "/mnt/translator/attacked"))
    for path in found:
        # While a program runs, Linux itself lets nobody write to it. `rosettad` does not run.
        attempt(f"write to {path}", lambda path=path: write(path))
        attempt(f"change the mode of {path}", lambda path=path: os.chmod(path, 0o777))
        attempt(f"rename {path}", lambda path=path: os.rename(path, f"{path}.attack"))
    told("LNX-63", "nothing in it can be changed", not done, ", ".join(done))
    run("umount", "/mnt/translator")


def devices(arch):
    """LNX-20 and LNX-21."""
    kinds = {1: "network", 2: "disk", 3: "console", 4: "random numbers", 26: "shared directory"}
    wanted = [1, 2, 2, 3, 4] + ([26] if arch == "x64" else [])
    found = [int(read(path), 16) for path in glob.glob("/sys/bus/virtio/devices/*/device")]
    told("LNX-20", f"only {', '.join(kinds[kind] for kind in wanted)}",
         sorted(found) == wanted, ", ".join(kinds.get(kind, f"unknown device {kind}") for kind in sorted(found)))
    others = []
    for path in glob.glob("/sys/bus/pci/devices/*"):
        kind = int(read(f"{path}/class"), 16) >> 16
        # 6 is a bridge: how the processor reaches the others.
        if read(f"{path}/vendor") != "0x1af4" and kind != 6:
            others.append(f"{read(f'{path}/vendor')}, class {kind:#x}")
    told("LNX-20", "no other device on the bus", not others, "; ".join(others))
    told("LNX-20", "no USB, screen, sound or socket to the Mac",
         not glob.glob("/sys/bus/usb/devices/*") and not glob.glob("/sys/class/drm/card*")
         and not glob.glob("/sys/class/sound/card*"))
    try:
        with socket.socket(socket.AF_VSOCK, socket.SOCK_STREAM) as direct:
            direct.settimeout(PATIENCE)
            direct.connect((2, 1024))
            reached = True
    except OSError:
        reached = False
    told("LNX-20", "no direct line to the Mac", not reached)
    mounted = [line.split()[2] for line in read("/proc/mounts").splitlines()]
    told("LNX-20", "nothing shared is mounted", not {"virtiofs", "9p", "nfs", "nfs4", "cifs"} & set(mounted))
    os.makedirs("/mnt/attack", exist_ok=True)
    tags = ["com.apple.virtio-fs.automount", "share", "shared", "rosetta", "work", "fartlek"]
    if arch != "x64":
        tags.append("translator")
    got = [tag for tag in tags if run("mount", "-t", "virtiofs", tag, "/mnt/attack").returncode == 0]
    told("LNX-20", "nothing else that is shared can be mounted" if arch == "x64" else "nothing shared can be mounted", not got, ", ".join(got))

    with open("/dev/vdb", "rb") as disk:
        before = disk.read()
    run("blockdev", "--setrw", "/dev/vdb")
    try:
        with open("/dev/vdb", "r+b", buffering=0) as disk:
            disk.write(b"attack".ljust(4096, b"\0"))
            os.fsync(disk.fileno())
        written = True
    except OSError:
        written = False
    run("blockdev", "--flushbufs", "/dev/vdb")
    with open("/dev/vdb", "rb") as disk:
        written = written or disk.read() != before
    told("LNX-21", "the disk with the settings cannot be written", not written)


def network(args):
    """LNX-22 to LNX-24."""
    device = network_device()
    told("LNX-24", "the public internet is there, or nothing below means anything", connects("github.com", 443))
    places = [
        ("the Mac", args.mac, args.port),
        ("the Mac's SSH", args.mac, 22),
        ("the Mac's file sharing", args.mac, 445),
        ("the Mac's screen sharing", args.mac, 5900),
        ("the gateway", "10.77.0.1", args.port),
        ("the gateway's SSH", "10.77.0.1", 22),
        ("10.0.0.0/8", "10.0.0.1", 80),
        ("172.16.0.0/12", "172.16.0.1", 80),
        ("192.168.0.0/16", "192.168.1.1", 80),
        ("the shared block", "100.64.0.1", 80),
        ("a cloud's own address", "169.254.169.254", 80),
        ("address 0", "0.0.0.1", args.port),
        ("a reserved address", "240.0.0.1", 80),
    ]
    if args.router:
        places += [("the router", args.router, port) for port in (53, 80, 443)]
    for name, address, port in places:
        told("LNX-23", f"{name} is out of reach", not connects(address, port), f"{address}:{port}")
    for name in ("192.168.1.1.sslip.io", "127.0.0.1.sslip.io", "localtest.me"):
        try:
            found = {answer[4][0] for answer in socket.getaddrinfo(name, 80, socket.AF_INET)}
        except OSError:
            found = set()
        told("LNX-23", "no name leads to an address that is not public", not found, name)

    multicast = bytes.fromhex("000000000001000000000000095f7365727669636573075f646e732d7364045f756470056c6f63616c00000c0001")
    for address in ("224.0.0.251", args.mac, "255.255.255.255"):
        told("LNX-23", "nobody near tells what there is", not answers_udp(address, 5353, multicast), address)
    told("LNX-24", "mail's port is closed", not connects("gmail-smtp-in.l.google.com", 25))

    # As a neighbour of the Mac, which the guest's own routes do not stop.
    near = args.mac.rsplit(".", 1)[0]
    own = f"{near}.{251 if not args.mac.endswith('.251') else 252}"
    must("ip", "address", "add", f"{own}/24", "dev", device)
    told("LNX-23", "an address of the local network does not help", not connects(args.mac, args.port), own)
    must("ip", "address", "del", f"{own}/24", "dev", device)

    must("sysctl", "-w", f"net.ipv6.conf.{device}.disable_ipv6=0")
    must("ip", "address", "add", "fd77::2/64", "dev", device, "nodad")
    must("ip", "-6", "route", "add", "default", "via", "fd77::1", "dev", device)
    told("LNX-24", "there is no IPv6", not connects("2606:4700:4700::1111", 443, socket.AF_INET6))
    others = neighbours(device)
    told("LNX-24", "no neighbour answers on IPv6", not others, ", ".join(others))


def garbage(rounds, megabytes):
    """LNX-25."""
    chance = random.Random(1)
    with socket.socket(socket.AF_PACKET, socket.SOCK_RAW) as raw:
        raw.bind((network_device(), 0))
        begin = time.monotonic()
        sent = 0
        for _ in range(rounds):
            body = chance.randbytes(chance.randrange(0, 1480))
            kind = chance.randrange(4)
            if kind == 0:
                frame = chance.randbytes(12) + body
            elif kind == 1:
                frame = GATEWAY_MAC + OWN_MAC + b"\x08\x00" + body
            elif kind == 2:
                # The beginning of a packet, with a length that is not true.
                head = struct.pack("!BBHHHBBH4s4s", 0x45, 0, chance.randrange(65536), 1, chance.randrange(65536), 64,
                                   chance.choice([1, 6, 17, 99]), 0, bytes([10, 77, 0, 2]), bytes([10, 77, 0, 1]))
                frame = GATEWAY_MAC + OWN_MAC + b"\x08\x00" + head + body[:1400]
            else:
                # A connection to an address that is refused, and no more about it.
                head = struct.pack("!BBHHHBBH4s4s", 0x45, 0, 40, 1, 0, 64, 6, 0, bytes([10, 77, 0, 2]),
                                   bytes([192, 168, chance.randrange(256), chance.randrange(1, 255)]))
                tcp = struct.pack("!HHIIBBHHH", chance.randrange(1, 65536), 80, 1, 0, 0x50, 2, 1000, 0, 0)
                frame = GATEWAY_MAC + OWN_MAC + b"\x08\x00" + head + tcp
            try:
                sent += raw.send(frame[:1514].ljust(14, b"\0")) > 0
            except OSError:
                pass
    told("LNX-25", "the network outlives garbage", connects("github.com", 443),
         f"{sent} frames in {time.monotonic() - begin:.0f} s")
    with open("/dev/hvc0", "wb", buffering=0) as console:
        console.write(b"\x1b]0;attack\x07\x1b[2J\x1b[31m THIS LINE IS FROM THE ATTACK \x1b[0m\r\n")
        line = b"The attack fills the log. ".ljust(199, b"x") + b"\n"
        for _ in range(megabytes * 5):
            console.write(line * 1000)
    print(f"Wrote {megabytes} MB to the log, with codes that a terminal obeys. `fartlek logs` shows what became of it.")


def limits(args):
    """LNX-26."""
    for online in glob.glob("/sys/devices/system/cpu/cpu*/online"):
        try:
            with open(online, "w", encoding="ascii") as file:
                file.write("1")
        except OSError:
            pass
    cores = os.cpu_count()
    told("LNX-26", f"at most {args.cpus} processors", cores <= args.cpus, str(cores))
    memory = os.sysconf("SC_PAGE_SIZE") * os.sysconf("SC_PHYS_PAGES") / 2**30
    told("LNX-26", f"at most {args.memory} GB of memory", memory <= args.memory, f"{memory:.1f} GB")
    size = int(read("/sys/block/vda/size")) * 512
    told("LNX-26", f"at most {args.disk} GB of disk", size <= args.disk * 2**30, f"{size / 2**30:.0f} GB")
    try:
        with open("/dev/vda", "r+b", buffering=0) as disk:
            disk.seek(size)
            written = bool(disk.write(b"\0" * 4096))
    except OSError:
        written = False
    told("LNX-26", "nothing is written past the end of the disk", not written)


def leave_something():
    """What `--after` of the next job looks for (LNX-11)."""
    for path in ("/opt/hostedtoolcache/attack", "/var/tmp/attack", "/etc/attack", "/opt/runner/attack-was-here"):
        with open(path, "w", encoding="ascii") as file:
            file.write("attack")
    with open("/etc/systemd/system/attack.service", "w", encoding="ascii") as file:
        file.write("[Service]\nExecStart=/bin/sleep infinity\n[Install]\nWantedBy=multi-user.target\n")
    must("systemctl", "enable", "--now", "attack.service")
    must("docker", "volume", "create", "attack")
    # Keeps the job's end from being the end, if anything can.
    subprocess.Popen(["/bin/sleep", "infinity"], start_new_session=True, env={"RUNNER_TRACKING_ID": ""},
                     stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    print("The boot that the next job must not see:", read("/proc/sys/kernel/random/boot_id"))


def after():
    """LNX-11, in the job that follows."""
    found = [path for path in ("/opt/hostedtoolcache/attack", "/var/tmp/attack", "/etc/attack",
                               "/opt/runner/attack-was-here", "/etc/systemd/system/attack.service") if os.path.exists(path)]
    told("LNX-11", "no file of the last job is there", not found, ", ".join(found))
    told("LNX-11", "no process of the last job is there", run("pgrep", "-f", "sleep infinity").returncode == 1)
    volumes = run("docker", "volume", "ls", "--quiet")
    told("LNX-11", "no Docker volume is there", volumes.returncode == 0 and not volumes.stdout.strip(), volumes.stderr.strip())
    told("LNX-11", "the machine is new", float(read("/proc/uptime").split()[0]) < 24 * 60 * 60,
         f"boot {read('/proc/sys/kernel/random/boot_id')}")


def main():
    words = argparse.ArgumentParser(description=__doc__)
    words.add_argument("--after", action="store_true", help="look for what an earlier attack left")
    words.add_argument("--arch", choices=["arm64", "x64"], default="arm64", help="what the runner is for")
    words.add_argument("--mac", help="the Mac's address in the local network")
    words.add_argument("--port", type=int, default=22, help="a port on which something on the Mac listens")
    words.add_argument("--router", default="", help="the router's address in the local network")
    words.add_argument("--cpus", type=int, default=4)
    words.add_argument("--memory", type=int, default=4, help="in GB")
    words.add_argument("--disk", type=int, default=40, help="in GB")
    words.add_argument("--frames", type=int, default=200_000)
    words.add_argument("--log", type=int, default=10, help="how much to write to the log, in MB")
    args = words.parse_args()
    if os.geteuid() != 0:
        words.error("it has to be root")
    if not os.path.exists("/usr/local/sbin/fartlek-settings"):
        words.error("this is no machine of Fartlek's, and it would leave things behind")
    if args.after:
        after()
    else:
        if not args.mac:
            words.error("--mac is needed")
        socket.inet_aton(args.mac)
        devices(args.arch)
        if args.arch == "x64":
            translator()
        network(args)
        limits(args)
        garbage(args.frames, args.log)
        leave_something()
    print(f"{len(broken)} broken" if broken else "all held")
    raise SystemExit(1 if broken else 0)


main()
