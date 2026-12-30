//! `fartlek` in a terminal window, as a person sees it.

use std::fs::File;
use std::io::Read;
use std::num::NonZero;
use std::os::fd::OwnedFd;
use std::process::ExitStatus;
use std::sync::{Arc, Mutex};
use std::thread::{JoinHandle, spawn};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, WaitOptions, kill_process, waitpid};
use rustix::termios::{LocalModes, Termios, Winsize, tcgetattr, tcsetwinsize};

use super::{Fartlek, KilledOnDrop, LONGEST, join_within, terminal};

/// A terminal with a program in it. What the program writes goes to a terminal emulator, so what is on
/// the screen can be asked.
pub struct Window {
    process: KilledOnDrop,
    ours: OwnedFd,
    theirs: OwnedFd,
    modes: String,
    reader: JoinHandle<()>,
    pub emulator: Arc<Mutex<vt100::Parser>>,
}

/// How a program left its terminal.
pub struct Left {
    pub status: ExitStatus,
    pub emulator: vt100::Parser,
}

impl Window {
    /// Runs a command in a window of 80 columns and 24 rows.
    pub fn open(command: Fartlek) -> Self {
        let mut command = command.env("TERM", "xterm-256color").command;
        let (ours, theirs) = terminal(80);
        let side = || theirs.try_clone().expect("the terminal");
        command.stdin(side()).stdout(side()).stderr(side());
        let modes = modes(&theirs);
        let process = KilledOnDrop(command.spawn().expect("fartlek runs"));

        let emulator = Arc::new(Mutex::new(blank(80, 24)));
        let shown = emulator.clone();
        let mut from = File::from(ours.try_clone().expect("the terminal"));
        let reader = spawn(move || {
            let mut part = [0; 4096];
            // On Linux it ends with an error once nobody has the other side any more.
            while let Ok(length @ 1..) = from.read(&mut part) {
                shown.lock().expect("a screen").process(&part[..length]);
            }
        });
        Self {
            process,
            ours,
            theirs,
            modes,
            reader,
            emulator,
        }
    }

    pub fn text(&self) -> String {
        self.emulator.lock().expect("a screen").screen().contents()
    }

    /// Waits until this is on the screen.
    pub fn wait_for(&self, text: &str) {
        self.wait_until(text, |shown| shown.contains(text));
    }

    /// Waits until this is not on the screen any more.
    pub fn wait_without(&self, text: &str) {
        self.wait_until(text, |shown| !shown.contains(text));
    }

    fn wait_until(&self, text: &str, is_so: impl Fn(&str) -> bool) {
        let given_up = Instant::now() + Duration::from_secs(20);
        while !is_so(&self.text()) {
            let shown = self.text();
            assert!(Instant::now() < given_up, "waited for {text:?}:\n{shown}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn type_in(&self, text: &str) {
        rustix::io::write(&self.ours, text.as_bytes()).expect("typing");
    }

    pub fn resize(&self, columns: u16, rows: u16) {
        let size = Winsize {
            ws_row: rows,
            ws_col: columns,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let mut emulator = self.emulator.lock().expect("a screen");
        let screen = emulator.screen_mut();
        screen.set_size(some(rows), some(columns));
        tcsetwinsize(&self.ours, size).expect("a size");
        drop(emulator);
        // The system tells whoever has it as their controlling terminal, and nobody has this one.
        self.signal(Signal::WINCH);
    }

    pub fn signal(&self, signal: Signal) {
        kill_process(Pid::from_child(&self.process.0), signal).expect("a signal sent");
    }

    /// Has the program find everything that this does to it at the same moment.
    pub fn at_once(&self, act: impl FnOnce()) {
        self.signal(Signal::STOP);
        // It does not stop at once.
        let process = Pid::from_child(&self.process.0);
        waitpid(Some(process), WaitOptions::UNTRACED).expect("a program that has stopped");
        act();
        self.signal(Signal::CONT);
    }

    /// Waits for the program's end, and makes sure that it left the terminal as it found it.
    pub fn finish(self) -> Left {
        self.finish_within(LONGEST)
    }

    /// The same, for a test that knows that it will not end.
    pub fn finish_within(mut self, longest: Duration) -> Left {
        let emulator = self.emulator.clone();
        let shown = || emulator.lock().expect("a screen").screen().contents();
        let status = self.process.end_within(longest, shown);
        assert_eq!(modes(&self.theirs), self.modes);
        drop(self.theirs);
        join_within(longest, self.reader);
        let emulator =
            std::mem::replace(&mut *self.emulator.lock().expect("a screen"), blank(1, 1));
        let screen = emulator.screen();
        assert!(!screen.alternate_screen());
        assert!(!screen.hide_cursor());
        assert!(!screen.bracketed_paste());
        assert_eq!(screen.mouse_protocol_mode(), vt100::MouseProtocolMode::None);
        Left { status, emulator }
    }
}

fn blank(columns: u16, rows: u16) -> vt100::Parser {
    vt100::Parser::new(some(rows), some(columns), 0)
}

fn some(number: u16) -> NonZero<u16> {
    NonZero::new(number).expect("a size")
}

/// What a program can change about how a terminal works.
fn modes(terminal: &OwnedFd) -> String {
    let Termios {
        input_modes,
        output_modes,
        control_modes,
        local_modes,
        ..
    } = tcgetattr(terminal).expect("a terminal");
    // Not a mode: macOS sets it itself when a terminal goes back to reading whole lines, and takes it
    // away when somebody reads.
    let local_modes = local_modes - LocalModes::PENDIN;
    format!("{input_modes:?} {output_modes:?} {control_modes:?} {local_modes:?}")
}
