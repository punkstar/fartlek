//! What a person has to do so that macOS's privacy protection lets Fartlek use a volume (STO-33).

/// Where the daemon's program is on a Mac once it is installed (DMN-13). The services of runners run the
/// same file (D-014), and it is the one that macOS holds responsible for all that they and their jobs do.
pub const PROGRAM_ON_A_MAC: &str = "/Library/Application Support/Fartlek/fartlek";

/// Completes "because …".
pub const REFUSED: &str = "macOS's privacy protection does not let Fartlek look at it";

/// Which permission it takes, and how to give it, in whole sentences. Spike S-2 did it like this.
pub fn allow() -> String {
    format!(
        "Open System Settings, and there Privacy & Security, then Full Disk Access. Press +, then \
         Command-Shift-G, paste `{PROGRAM_ON_A_MAC}` and add it. Make sure that its switch is on, and \
         run `sudo fartlek daemon restart`. This covers the daemon, every runner and their jobs."
    )
}
