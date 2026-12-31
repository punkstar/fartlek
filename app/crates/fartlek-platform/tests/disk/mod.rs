//! Disk images on a Mac, which are disks to it.

use std::time::{Duration, Instant};

/// Ejects this disk, which an image is, like `/dev/disk7`. macOS's own `storagekitd` opens a disk now and
/// then to look at it. Until it is done, the volume goes and the disk is refused as busy.
pub fn eject(disk: &str) {
    let given_up = Instant::now() + Duration::from_secs(20);
    loop {
        let ran = std::process::Command::new("/usr/bin/hdiutil")
            .args(["detach", "-force", disk])
            .output();
        let ran = ran.expect("hdiutil");
        if ran.status.success() {
            return;
        }
        let said = String::from_utf8_lossy(&ran.stderr).into_owned();
        let is_early = Instant::now() < given_up;
        assert!(is_early && said.contains("Resource busy"), "{disk}: {said}");
        std::thread::sleep(Duration::from_millis(100));
    }
}
