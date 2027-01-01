//! Runs this test program once more, on a terminal, and has it panic there.

use std::fs::File;
use std::io::Read;
use std::num::NonZero;
use std::os::fd::OwnedFd;
use std::process::Command;

use rustix::fs::{Mode, OFlags};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{Termios, Winsize, tcgetattr, tcsetwinsize};
use tonic::Status;

use super::*;
use crate::outside::Reached;
use crate::{Begun, Checked, Findings, SignIn, Targets, TokenPage, Trouble};

/// How long the test below waits for its program (TUI-81).
const LONGEST: Duration = Duration::from_secs(45);

struct Panics;

#[tonic::async_trait(?Send)]
impl Outside for Panics {
    async fn reach(&self) -> Result<Reached, Trouble> {
        panic!("this panic is on purpose");
    }

    async fn sign_in(&self, _daemon: &Reached) -> SignIn {
        SignIn::As("octocat".to_owned())
    }

    async fn run_errand(&self, _daemon: &Reached, _errand: &Errand) -> Result<Begun, Trouble> {
        Err(Trouble::default())
    }

    async fn look_at_removal(
        &self,
        _daemon: &Reached,
        _runners: &[String],
    ) -> Result<Vec<Vec<String>>, Trouble> {
        Err(Trouble::default())
    }

    async fn look_at_repair(
        &self,
        _daemon: &Reached,
        _runners: &[String],
    ) -> Result<Vec<Vec<String>>, Trouble> {
        Err(Trouble::default())
    }

    async fn targets(&self, _daemon: &Reached) -> Result<Targets, Trouble> {
        Err(Trouble::default())
    }

    async fn check_target(&self, _daemon: &Reached, _target: &str) -> Result<Checked, Trouble> {
        Err(Trouble::default())
    }

    async fn token_page(
        &self,
        _daemon: &Reached,
        _repositories: &[String],
        _org: bool,
    ) -> Result<TokenPage, Trouble> {
        Err(Trouble::default())
    }

    async fn open(&self, _address: &str) -> bool {
        false
    }

    async fn check_machine(&self, _daemon: &Reached) -> Result<Findings, Trouble> {
        Err(Trouble::default())
    }

    fn explain(&self, _what: &str, _status: &Status) -> Trouble {
        Trouble::default()
    }
}

#[tokio::test]
#[ignore = "it takes over the terminal; the test below runs it on one of its own"]
async fn panics_on_its_terminal() {
    let options = Options {
        version: "1.0.0",
        host: "mini.local".to_owned(),
        color: true,
    };
    let _ = run(options, &Panics).await;
}

#[test]
fn tui_8_a_panic_leaves_the_terminal_as_it_was() {
    let (ours, theirs) = terminal();
    let before = modes(&tcgetattr(&theirs).unwrap());
    let side = || theirs.try_clone().unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["run::tests::panics_on_its_terminal", "--exact"])
        .args(["--ignored", "--nocapture"])
        .env_remove("RUST_BACKTRACE")
        .stdin(side())
        .stdout(side())
        .stderr(side())
        .spawn()
        .unwrap();
    let printed = std::thread::spawn(move || {
        let (mut ours, mut printed) = (File::from(ours), vec![]);
        // On Linux it ends with an error once nobody has the other side any more.
        let _ = ours.read_to_end(&mut printed);
        printed
    });
    let given_up = Instant::now() + LONGEST;
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > given_up {
            child.kill().unwrap();
            panic!("waited for the program to end after its panic");
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let after = modes(&tcgetattr(&theirs).unwrap());
    drop(theirs);
    while !printed.is_finished() {
        let waiting = Instant::now() < given_up;
        assert!(waiting, "waited for the output to end");
        std::thread::sleep(Duration::from_millis(1));
    }
    let printed = printed.join().unwrap();

    assert!(!status.success());
    assert_eq!(after, before);

    let text = String::from_utf8_lossy(&printed);
    let at = |what: &str| {
        text.find(what)
            .unwrap_or_else(|| panic!("no {what:?}: {text:?}"))
    };
    // It had begun to draw, and what is said about the panic is not on the screen that goes away.
    assert!(at("\x1b[?1049h") < at("fartlek"));
    assert!(at("fartlek") < at("\x1b[?1049l"));
    assert!(at("\x1b[?1049l") < at("this panic is on purpose"));

    let size = |number| NonZero::new(number).unwrap();
    let mut emulator = vt100::Parser::new(size(24), size(80), 0);
    emulator.process(&printed);
    let screen = emulator.screen();
    assert!(!screen.alternate_screen());
    assert!(!screen.hide_cursor());
    assert!(!screen.bracketed_paste());
    assert_eq!(screen.mouse_protocol_mode(), vt100::MouseProtocolMode::None);
    assert!(screen.contents().contains("this panic is on purpose"));
}

/// Both sides of a new terminal.
fn terminal() -> (OwnedFd, OwnedFd) {
    let ours = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
    grantpt(&ours).unwrap();
    unlockpt(&ours).unwrap();
    let name = ptsname(&ours, Vec::new()).unwrap();
    let flags = OFlags::RDWR | OFlags::NOCTTY;
    let theirs = rustix::fs::open(&*name, flags, Mode::empty()).unwrap();
    let size = Winsize {
        ws_row: 24,
        ws_col: 80,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    tcsetwinsize(&theirs, size).unwrap();
    (ours, theirs)
}

/// What raw mode changes.
fn modes(termios: &Termios) -> String {
    format!(
        "{:?} {:?} {:?} {:?}",
        termios.input_modes, termios.output_modes, termios.control_modes, termios.local_modes
    )
}
