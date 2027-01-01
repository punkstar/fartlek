//! Puts it together: waits for something to happen, tells the application, and draws.

use std::io;
use std::pin::pin;
use std::time::{Duration, Instant, SystemTime};

use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::mpsc::{Receiver, Sender, UnboundedSender, channel, unbounded_channel};
use tokio::sync::watch;

use crate::outside::{Outside, Wanted, follow};
use crate::terminal::Terminal;
use crate::wishes::Wishes;
use crate::{App, Errand, Message};

/// How many messages wait for the screen at most. What is more waits at the daemon.
const QUEUE: usize = 256;

pub struct Options {
    /// The version of this program (TUI-26).
    pub version: &'static str,
    /// The name of this machine.
    pub host: String,
    /// Whether to use colour (TUI-7).
    pub color: bool,
}

/// Opens the interface and returns when the person leaves it, or when the program is asked to end. The
/// terminal is then as it was (TUI-8).
///
/// Standard input and standard output have to be a terminal.
pub async fn run(options: Options, outside: &dyn Outside) -> io::Result<()> {
    // Before the terminal is changed, so that none of these ends the program without putting it back.
    let mut ends = [
        signal(SignalKind::terminate())?,
        signal(SignalKind::hangup())?,
        signal(SignalKind::interrupt())?,
    ];
    let [terminate, hangup, interrupt] = &mut ends;

    let mut terminal = Terminal::take()?;
    let Options {
        version,
        host,
        color,
    } = options;
    let (size, now) = (terminal.size(), SystemTime::now());
    let mut app = App::new(version, host, color, size, now);
    // Before anybody is asked anything (TUI-2).
    draw(&mut app, &mut terminal)?;

    let (keyboard, mut typed) = channel(QUEUE);
    read_terminal(keyboard)?;
    let (tell, mut told) = channel(QUEUE);
    let (wish, wishes) = watch::channel(Wishes::default());
    let (want, checkup) = watch::channel(None);
    let (send, errands) = unbounded_channel();
    let wanted = Wanted { wishes, checkup };
    let mut following = pin!(follow(outside, tell, wanted, errands));

    while !app.is_leaving() {
        let moves_in = app.moves_in();
        tokio::select! {
            biased;
            _ = terminate.recv() => break,
            _ = hangup.recv() => break,
            _ = interrupt.recv() => break,
            event = typed.recv() => match event {
                Some(event) => {
                    update(&mut app, event);
                    while let Ok(event) = typed.try_recv() {
                        update(&mut app, event);
                    }
                }
                // The terminal is gone.
                None => break,
            },
            Some(message) = told.recv() => {
                app.update(message);
                take_waiting(&mut app, &mut told);
            }
            () = pause(moves_in) => {}
            // It goes on for as long as this does.
            () = &mut following => break,
        }
        draw(&mut app, &mut terminal)?;
        wish.send_if_modified(|wishes| {
            let before = std::mem::replace(wishes, app.wishes());
            *wishes != before
        });
        want.send_if_modified(|wanted| {
            let before = std::mem::replace(wanted, app.wants_checkup());
            *wanted != before
        });
        send_errands(&mut app, &send);
    }
    // A key that was pressed just before the last one counts too.
    send_errands(&mut app, &send);
    drop(terminal);
    // Whatever is on its way gets there. The operations that begin with it need nobody here (TUI-5).
    let come_back = async {
        while app.is_asking() {
            tokio::select! {
                Some(message) = told.recv() => app.update(message),
                () = &mut following => return,
            }
        }
    };
    tokio::select! {
        () = come_back => {}
        () = tokio::time::sleep(PATIENCE) => {}
        // Whoever cannot wait presses Ctrl-C once more.
        _ = interrupt.recv() => {}
        _ = terminate.recv() => {}
    }
    Ok(())
}

/// How long the program stays after its last frame for the daemon to answer.
const PATIENCE: Duration = Duration::from_secs(5);

fn send_errands(app: &mut App, send: &UnboundedSender<Errand>) {
    for errand in app.take_errands() {
        // Whoever takes them is there for as long as this is.
        let _ = send.send(errand);
    }
}

fn draw(app: &mut App, terminal: &mut Terminal) -> io::Result<()> {
    let size = terminal.size();
    app.look(SystemTime::now(), size);
    terminal.draw(size, |frame| app.draw(frame))
}

fn update(app: &mut App, event: crossterm::event::Event) {
    if let Some(message) = Message::from_terminal(event) {
        app.update(message);
    }
}

/// How long it goes on taking things in before it draws, and looks whether a key was pressed.
const AT_ONCE: Duration = Duration::from_millis(20);

/// Takes in what has arrived meanwhile, so that many changes at once are one frame. A daemon that never
/// stops talking still lets something be drawn.
fn take_waiting(app: &mut App, told: &mut Receiver<Message>) {
    let until = Instant::now() + AT_ONCE;
    while Instant::now() < until {
        match told.try_recv() {
            Ok(message) => app.update(message),
            Err(_) => return,
        }
    }
}

async fn pause(time: Option<Duration>) {
    match time {
        Some(time) => tokio::time::sleep(time).await,
        None => std::future::pending().await,
    }
}

/// Reads the terminal in a thread of its own. Reading waits, and goes round and round for ever when the
/// terminal is gone, so nothing may have to wait for it. It ends with the program.
fn read_terminal(keyboard: Sender<crossterm::event::Event>) -> io::Result<()> {
    let read = move || {
        while let Ok(event) = crossterm::event::read() {
            if keyboard.blocking_send(event).is_err() {
                return;
            }
        }
    };
    let thread = std::thread::Builder::new().name("terminal".to_owned());
    thread.spawn(read)?;
    Ok(())
}

#[cfg(test)]
mod tests;
