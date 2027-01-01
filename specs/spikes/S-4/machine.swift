// Spike S-4. Starts one Linux machine with Apple's Virtualization framework and writes down what
// happens, each line with the milliseconds since this program began. It is thrown away afterwards.
//
// machine --kernel <file> --initrd <file> --do <what the guest does>
//         [--disk <file>] [--network] [--hosts <a/port,b/port>] [--cpus <n>] [--memory <MB>]
import Foundation
import SystemConfiguration
import Virtualization

let began = Date()
let lock = NSLock()

func say(_ text: String) {
    let line = String(format: "%8d ms  %@\n", Int(Date().timeIntervalSince(began) * 1000), text)
    lock.lock()
    FileHandle.standardOutput.write(Data(line.utf8))
    lock.unlock()
}

func fail(_ text: String) -> Never {
    say("host: FAILED: \(text)")
    exit(1)
}

func atTheScreen() -> String {
    SCDynamicStoreCopyConsoleUser(nil, nil, nil) as String? ?? "nobody"
}

var options: [String: String] = [:]
var words = Array(CommandLine.arguments.dropFirst())
while let name = words.first {
    words.removeFirst()
    if name == "--network" { options[name] = "yes"; continue }
    guard name.hasPrefix("--"), let value = words.first else { fail("unknown argument \(name)") }
    words.removeFirst()
    options[name] = value
}

// The other end of the machine's network. It answers the guest when it asks who 192.168.77.1 is, so
// that the guest sends, and it counts what arrives. It forwards nothing.
final class Gateway: @unchecked Sendable {
    let guest: FileHandle
    private let ours: Int32
    private var frames = 0
    private var bytes = 0

    init() {
        var ends: [Int32] = [0, 0]
        guard socketpair(AF_UNIX, SOCK_DGRAM, 0, &ends) == 0 else { fail("socketpair: \(errno)") }
        var size: Int32 = 1 << 20
        for end in ends { setsockopt(end, SOL_SOCKET, SO_SNDBUF, &size, 4) }
        size = 4 << 20
        for end in ends { setsockopt(end, SOL_SOCKET, SO_RCVBUF, &size, 4) }
        ours = ends[0]
        guest = FileHandle(fileDescriptor: ends[1], closeOnDealloc: false)
    }

    func run() {
        var frame = [UInt8](repeating: 0, count: 65536)
        var lastReport = Date()
        var limit = timeval(tv_sec: 5, tv_usec: 0)
        setsockopt(ours, SOL_SOCKET, SO_RCVTIMEO, &limit, socklen_t(MemoryLayout<timeval>.size))
        while true {
            let count = read(ours, &frame, frame.count)
            if count > 0 {
                frames += 1
                bytes += count
                answer(frame, count)
            }
            if frames > 0, Date().timeIntervalSince(lastReport) > 5 {
                say("host: network: \(frames) frames and \(bytes / 1_000_000) MB so far, none passed on")
                lastReport = Date()
            }
        }
    }

    private func answer(_ frame: [UInt8], _ count: Int) {
        // An ARP request (type 0x0806, operation 1) for 192.168.77.1.
        guard count >= 42, frame[12] == 8, frame[13] == 6, frame[21] == 1,
              Array(frame[38..<42]) == [192, 168, 77, 1] else { return }
        let mac: [UInt8] = [2, 0, 0, 0, 0, 1]
        let asker = Array(frame[6..<12])
        let reply = asker + mac + [8, 6, 0, 1, 8, 0, 6, 4, 0, 2] + mac + [192, 168, 77, 1] + asker + Array(frame[28..<32])
        _ = reply.withUnsafeBytes { write(ours, $0.baseAddress, $0.count) }
    }
}

final class Watcher: NSObject, VZVirtualMachineDelegate {
    func guestDidStop(_ machine: VZVirtualMachine) { say("host: the guest ended"); exit(0) }
    func virtualMachine(_ machine: VZVirtualMachine, didStopWithError error: Error) { fail("the machine stopped: \(error)") }
}

say("host: user \(getuid()), process \(getpid()), at the screen: \(atTheScreen()), supported: \(VZVirtualMachine.isSupported)")
guard let kernel = options["--kernel"], let initrd = options["--initrd"] else { fail("--kernel and --initrd are needed") }

let config = VZVirtualMachineConfiguration()
let loader = VZLinuxBootLoader(kernelURL: URL(fileURLWithPath: kernel))
loader.initialRamdiskURL = URL(fileURLWithPath: initrd)
loader.commandLine = "console=hvc0 quiet spike.do=\(options["--do"] ?? "nothing") spike.hosts=\(options["--hosts"] ?? "")"
config.bootLoader = loader
config.platform = VZGenericPlatformConfiguration()
config.cpuCount = Int(options["--cpus"] ?? "2") ?? 2
config.memorySize = UInt64(options["--memory"] ?? "2048").map { $0 << 20 } ?? 2 << 30
config.entropyDevices = [VZVirtioEntropyDeviceConfiguration()]

let output = Pipe()
let console = VZVirtioConsoleDeviceSerialPortConfiguration()
console.attachment = VZFileHandleSerialPortAttachment(fileHandleForReading: nil, fileHandleForWriting: output.fileHandleForWriting)
config.serialPorts = [console]
var rest = Data()
output.fileHandleForReading.readabilityHandler = { handle in
    rest.append(handle.availableData)
    while let end = rest.firstIndex(of: 10) {
        let line = String(decoding: rest[rest.startIndex..<end], as: UTF8.self).filter { $0 >= " " }
        rest = Data(rest[rest.index(after: end)...])
        say(String(line.prefix(300)))
    }
}

if let disk = options["--disk"] {
    do {
        let file = try VZDiskImageStorageDeviceAttachment(url: URL(fileURLWithPath: disk), readOnly: false)
        config.storageDevices = [VZVirtioBlockDeviceConfiguration(attachment: file)]
    } catch { fail("the disk \(disk): \(error)") }
}
if options["--network"] != nil {
    let gateway = Gateway()
    let device = VZVirtioNetworkDeviceConfiguration()
    device.attachment = VZFileHandleNetworkDeviceAttachment(fileHandle: gateway.guest)
    config.networkDevices = [device]
    Thread.detachNewThread { gateway.run() }
}

do { try config.validate() } catch { fail("the configuration is refused: \(error)") }
say("host: starting")
let watcher = Watcher()
let machine = VZVirtualMachine(configuration: config)
machine.delegate = watcher
machine.start { result in
    switch result {
    case .success: say("host: macOS says that the machine runs")
    case .failure(let error): fail("macOS did not start the machine: \(error)")
    }
}
let clock = DispatchSource.makeTimerSource(queue: .main)
clock.schedule(deadline: .now() + 30, repeating: 30)
clock.setEventHandler { say("host: still here, at the screen: \(atTheScreen())") }
clock.resume()
dispatchMain()
