//! Linux machines, with Apple's Virtualization framework.

use std::io;
use std::os::fd::{IntoRawFd, OwnedFd};
use std::path::Path;
use std::sync::Mutex;

use async_trait::async_trait;
use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_foundation::{
    NSArray, NSError, NSFileHandle, NSObject, NSObjectProtocol, NSString, NSURL,
};
use objc2_virtualization::{
    VZDirectorySharingDeviceConfiguration, VZDiskImageCachingMode,
    VZDiskImageStorageDeviceAttachment, VZDiskImageSynchronizationMode,
    VZFileHandleNetworkDeviceAttachment, VZFileHandleSerialPortAttachment,
    VZGenericPlatformConfiguration, VZLinuxBootLoader, VZMACAddress,
    VZVirtioBlockDeviceConfiguration, VZVirtioConsoleDeviceSerialPortConfiguration,
    VZVirtioEntropyDeviceConfiguration, VZVirtioNetworkDeviceConfiguration, VZVirtualMachine,
    VZVirtualMachineConfiguration, VZVirtualMachineDelegate,
};
#[cfg(target_arch = "aarch64")]
use objc2_virtualization::{
    VZLinuxRosettaAvailability, VZLinuxRosettaDirectoryShare, VZVirtioFileSystemDeviceConfiguration,
};
use tokio::sync::oneshot;

use super::MacOs;
use crate::machines::{grow, not_cloned};
use crate::{Error, MachineSpec, Machines, Result};

/// Takes the one answer there will be: how the machine ended.
struct Answer(Mutex<Option<oneshot::Sender<std::result::Result<(), String>>>>);

impl Answer {
    fn give(&self, answer: std::result::Result<(), String>) {
        let sender = self.0.lock().ok().and_then(|mut sender| sender.take());
        if let Some(sender) = sender {
            // Nobody may be waiting any more.
            let _ = sender.send(answer);
        }
    }
}

define_class!(
    // SAFETY: NSObject has no rules for its subclasses, and this has no `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "FartlekMachineWatcher"]
    #[ivars = Answer]
    struct Watcher;

    // SAFETY: NSObjectProtocol has no rules of its own.
    unsafe impl NSObjectProtocol for Watcher {}

    // SAFETY: the methods have the types that the protocol says.
    unsafe impl VZVirtualMachineDelegate for Watcher {
        #[unsafe(method(guestDidStopVirtualMachine:))]
        fn guest_did_stop(&self, _machine: &VZVirtualMachine) {
            self.ivars().give(Ok(()));
        }

        #[unsafe(method(virtualMachine:didStopWithError:))]
        fn did_stop_with_error(&self, _machine: &VZVirtualMachine, error: &NSError) {
            self.ivars().give(Err(told(error)));
        }
    }
);

impl Watcher {
    fn new(answer: Answer) -> Retained<Self> {
        let this = Self::alloc().set_ivars(answer);
        // SAFETY: this is how NSObject is made.
        unsafe { msg_send![super(this), init] }
    }
}

fn told(error: &NSError) -> String {
    let error = error.localizedDescription().to_string();
    error.trim_end_matches('.').to_owned()
}

fn url(path: &Path) -> std::result::Result<Retained<NSURL>, String> {
    let path = path
        .to_str()
        .ok_or_else(|| format!("the name of {path:?} is not text"))?;
    Ok(NSURL::fileURLWithPath(&NSString::from_str(path)))
}

fn handle(descriptor: OwnedFd) -> Retained<NSFileHandle> {
    // The handle closes it.
    NSFileHandle::initWithFileDescriptor_closeOnDealloc(
        NSFileHandle::alloc(),
        descriptor.into_raw_fd(),
        true,
    )
}

fn disk(
    path: &Path,
    read_only: bool,
) -> std::result::Result<Retained<VZVirtioBlockDeviceConfiguration>, String> {
    let url = url(path)?;
    // SAFETY: all that is passed is valid. Nothing of the disk outlives the machine, so nothing waits
    // until it is written for good.
    unsafe {
        let file = VZDiskImageStorageDeviceAttachment::initWithURL_readOnly_cachingMode_synchronizationMode_error(
            VZDiskImageStorageDeviceAttachment::alloc(),
            &url,
            read_only,
            VZDiskImageCachingMode::Cached,
            VZDiskImageSynchronizationMode::None,
        )
        .map_err(|error| format!("the disk {path:?} cannot be used: {}", told(&error)))?;
        Ok(VZVirtioBlockDeviceConfiguration::initWithAttachment(
            VZVirtioBlockDeviceConfiguration::alloc(),
            &file,
        ))
    }
}

fn configuration(
    machine: MachineSpec,
) -> std::result::Result<Retained<VZVirtualMachineConfiguration>, String> {
    let address = machine.network_address.map(|byte| format!("{byte:02x}"));
    let address = NSString::from_str(&address.join(":"));
    let kernel = url(&machine.kernel)?;
    let initrd = url(&machine.initrd)?;
    let disks = [disk(&machine.disk, false)?, disk(&machine.settings, true)?];
    let translator = machine.translator.then(translator).transpose()?;
    let cpus = usize::try_from(machine.cpus).map_err(|error| error.to_string())?;
    // SAFETY: every object is of the class that the method takes, and made in the way that the
    // framework's documentation says. None of it is shared with another thread.
    unsafe {
        let loader = VZLinuxBootLoader::initWithKernelURL(VZLinuxBootLoader::alloc(), &kernel);
        loader.setInitialRamdiskURL(Some(&initrd));
        loader.setCommandLine(&NSString::from_str(&machine.command_line));

        let console = VZVirtioConsoleDeviceSerialPortConfiguration::new();
        let output =
            VZFileHandleSerialPortAttachment::initWithFileHandleForReading_fileHandleForWriting(
                VZFileHandleSerialPortAttachment::alloc(),
                None,
                Some(&handle(machine.console)),
            );
        console.setAttachment(Some(&output));

        let network = VZVirtioNetworkDeviceConfiguration::new();
        let gateway = VZFileHandleNetworkDeviceAttachment::initWithFileHandle(
            VZFileHandleNetworkDeviceAttachment::alloc(),
            &handle(machine.network),
        );
        network.setAttachment(Some(&gateway));
        let address = VZMACAddress::initWithString(VZMACAddress::alloc(), &address)
            .ok_or("its network address is not one")?;
        network.setMACAddress(&address);

        let configuration = VZVirtualMachineConfiguration::new();
        configuration.setBootLoader(Some(&loader));
        configuration.setPlatform(&VZGenericPlatformConfiguration::new());
        configuration.setCPUCount(cpus);
        configuration.setMemorySize(machine.memory);
        configuration.setEntropyDevices(&NSArray::from_retained_slice(&[Retained::into_super(
            VZVirtioEntropyDeviceConfiguration::new(),
        )]));
        configuration.setSerialPorts(&NSArray::from_retained_slice(&[Retained::into_super(
            console,
        )]));
        configuration.setNetworkDevices(&NSArray::from_retained_slice(&[Retained::into_super(
            network,
        )]));
        configuration.setStorageDevices(&NSArray::from_retained_slice(
            &disks.map(Retained::into_super),
        ));
        if let Some(translator) = translator {
            configuration.setDirectorySharingDevices(&NSArray::from_retained_slice(&[translator]));
        }
        configuration
            .validateWithError()
            .map_err(|error| told(&error))?;
        Ok(configuration)
    }
}

/// Starts the machine. Runs on `queue`, as everything does that touches the machine from then on.
fn start(machine: MachineSpec, queue: &DispatchQueue, answer: Answer) {
    let configuration = match configuration(machine) {
        Ok(configuration) => configuration,
        Err(why) => return answer.give(Err(why)),
    };
    let watcher = Watcher::new(answer);
    // SAFETY: the queue is a serial one and this runs on it. The machine and its delegate are never
    // freed, so the framework, which does not keep the delegate alive, always finds it.
    unsafe {
        let machine = VZVirtualMachine::initWithConfiguration_queue(
            VZVirtualMachine::alloc(),
            &configuration,
            queue,
        );
        machine.setDelegate(Some(ProtocolObject::from_ref(&*watcher)));
        let started = {
            let watcher = watcher.clone();
            RcBlock::new(move |error: *mut NSError| {
                // It is null if the machine started.
                if let Some(error) = error.as_ref() {
                    watcher.ivars().give(Err(told(error)));
                }
            })
        };
        machine.startWithCompletionHandler(&started);
        std::mem::forget(machine);
    }
    std::mem::forget(watcher);
}

#[async_trait]
impl Machines for MacOs {
    async fn run(&self, machine: MachineSpec) -> Result<()> {
        let failed = |why: String| Error::Failed {
            what: "run a Linux machine".to_owned(),
            why,
        };
        // SAFETY: it only reads what the processor and the system can do.
        if !unsafe { VZVirtualMachine::isSupported() } {
            return Err(failed(
                "this Mac does not support virtualization".to_owned(),
            ));
        }
        let (sender, ended) = oneshot::channel();
        {
            let queue = DispatchQueue::new("tech.nickjones.fartlek.machine", None);
            let on = queue.clone();
            queue.exec_async(move || {
                start(machine, &on, Answer(Mutex::new(Some(sender))));
            });
        }
        let ended = ended.await.map_err(|error| failed(error.to_string()))?;
        ended.map_err(failed)
    }

    async fn clone_disk(&self, image: &Path, to: &Path, size: u64) -> Result<()> {
        clone(image, to, size).map_err(|error| not_cloned(to, &error))
    }

    fn has_translator(&self) -> Result<bool> {
        Ok(has_translator())
    }
}

/// By this name the guest finds the directory with the translator.
#[cfg(target_arch = "aarch64")]
const TRANSLATOR: &str = "translator";

/// macOS 27 and later always have it. Before that it comes with Rosetta.
#[cfg(target_arch = "aarch64")]
fn has_translator() -> bool {
    // SAFETY: it only reads what there is.
    let found = unsafe { VZLinuxRosettaDirectoryShare::availability() };
    found == VZLinuxRosettaAvailability::Installed
}

/// A Mac with an Intel processor starts no machines for Arm.
#[cfg(not(target_arch = "aarch64"))]
fn has_translator() -> bool {
    false
}

/// The one directory that a machine can share with this Mac (LNX-63).
#[cfg(target_arch = "aarch64")]
fn translator() -> std::result::Result<Retained<VZDirectorySharingDeviceConfiguration>, String> {
    // SAFETY: all that is passed is valid, and the directory is one that macOS chooses.
    unsafe {
        let share =
            VZLinuxRosettaDirectoryShare::initWithError(VZLinuxRosettaDirectoryShare::alloc())
                .map_err(|error| {
                    format!(
                        "the translator for Intel programs is missing: {}",
                        told(&error)
                    )
                })?;
        let device = VZVirtioFileSystemDeviceConfiguration::initWithTag(
            VZVirtioFileSystemDeviceConfiguration::alloc(),
            &NSString::from_str(TRANSLATOR),
        );
        device.setShare(Some(&share));
        Ok(Retained::into_super(device))
    }
}

#[cfg(not(target_arch = "aarch64"))]
fn translator() -> std::result::Result<Retained<VZDirectorySharingDeviceConfiguration>, String> {
    Err("this Mac has no translator for Intel programs".to_owned())
}

fn clone(image: &Path, to: &Path, size: u64) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let image = std::fs::File::open(image)?;
    rustix::fs::fclonefileat(
        &image,
        rustix::fs::CWD,
        to,
        // Otherwise root's file would stay root's where that is possible.
        rustix::fs::CloneFlags::NOOWNERCOPY,
    )?;
    // It has the image's mode, which lets nobody write.
    std::fs::set_permissions(to, std::fs::Permissions::from_mode(0o600))?;
    grow(&std::fs::OpenOptions::new().write(true).open(to)?, size)
}

#[cfg(test)]
mod tests {
    use super::{has_translator, translator};

    #[test]
    fn lnx_64_what_is_said_about_the_translator_is_true() {
        // Not every Mac has one, so this compares two answers of macOS.
        assert_eq!(translator().is_ok(), has_translator());
    }
}
