// Spike S-5. Starts one Linux machine for Arm with Apple's Virtualization framework, which is given the
// Mac's translator for Intel programs, and prints what the guest says. It is thrown away afterwards.
//
// machine <kernel> <initrd>
import Foundation
import Virtualization

func say(_ text: String) { FileHandle.standardOutput.write(Data("host: \(text)\n".utf8)) }
func fail(_ text: String) -> Never { say("FAILED: \(text)"); exit(1) }

final class Watcher: NSObject, VZVirtualMachineDelegate {
    func guestDidStop(_ machine: VZVirtualMachine) { say("the guest ended"); exit(0) }
    func virtualMachine(_ machine: VZVirtualMachine, didStopWithError error: Error) { fail("the machine stopped: \(error)") }
}

guard CommandLine.arguments.count == 3 else { fail("a kernel and an initrd are needed") }
say("user \(getuid()), supported: \(VZVirtualMachine.isSupported)")
switch VZLinuxRosettaDirectoryShare.availability {
case .installed: say("the translator is there")
case .notInstalled: fail("the translator is not installed")
case .notSupported: fail("this Mac has no translator")
@unknown default: fail("macOS gave an unknown answer about the translator")
}

let loader = VZLinuxBootLoader(kernelURL: URL(fileURLWithPath: CommandLine.arguments[1]))
loader.initialRamdiskURL = URL(fileURLWithPath: CommandLine.arguments[2])
loader.commandLine = "console=hvc0 quiet"
let console = VZVirtioConsoleDeviceSerialPortConfiguration()
console.attachment = VZFileHandleSerialPortAttachment(
    fileHandleForReading: nil, fileHandleForWriting: FileHandle.standardOutput)
let shared = VZVirtioFileSystemDeviceConfiguration(tag: "translator")
let config = VZVirtualMachineConfiguration()
do { shared.share = try VZLinuxRosettaDirectoryShare() } catch { fail("the translator: \(error)") }
config.bootLoader = loader
config.platform = VZGenericPlatformConfiguration()
config.cpuCount = 4
config.memorySize = 6 << 30
config.entropyDevices = [VZVirtioEntropyDeviceConfiguration()]
config.serialPorts = [console]
config.directorySharingDevices = [shared]
do { try config.validate() } catch { fail("the configuration: \(error)") }

let machine = VZVirtualMachine(configuration: config)
let watcher = Watcher()
machine.delegate = watcher
machine.start { result in
    if case .failure(let error) = result { fail("the machine did not start: \(error)") }
    say("the machine runs")
}
dispatchMain()
