//! Puts it together: waits for something to happen, tells the application, and draws.

use std::io;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::mpsc::{Receiver, Sender, channel};

use crate::outside::{Outside, follow};
use crate::terminal::Terminal;
use crate::{App, Message};

/// How many messages wait for the screen at most. What is more waits at the daemon.
const QUEUE: usize = 256;

pub struct Options {
    /// The name of this machine.
    pub host: String,
    /// Whether to use colour (TUI-7).
    pub color: bool,
}

/// Opens the interface and returns when the person leaves it, or when the program is asked to end. The
/// terminal is then as it was (TUI-8).
///
/// Standard input and standard output have to be a terminal.
pub async fn run(options: Options, outside: Arc<dyn Outside>) -> io::Result<()> {
    // Before the terminal is changed, so that none of these ends the program without putting it back.
    let mut ends = [
        signal(SignalKind::terminate())?,
        signal(SignalKind::hangup())?,
        signal(SignalKind::interrupt())?,
    ];
    let [terminate, hangup, interrupt] = &mut ends;

    let mut terminal = Terminal::take()?;
    let Options { host, color } = options;
    let mut app = App::new(host, color, terminal.size(), SystemTime::now());
    // Before anybody is asked anything (TUI-2).
    draw(&mut app, &mut terminal)?;

    let (keyboard, mut typed) = channel(QUEUE);
    read_terminal(keyboard)?;
    let (tell, mut told) = channel(QUEUE);
    let mut following = tokio::spawn(follow(outside, tell));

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
            ended = &mut following => {
                // It never ends by itself. If it panicked, so does this.
                if let Err(error) = ended && error.is_panic() {
                    std::panic::resume_unwind(error.into_panic());
                }
                break;
            }
        }
        draw(&mut app, &mut terminal)?;
    }
    following.abort();
    Ok(())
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

/// Takes in what has arrived meanwhile, so that many changes at once are one frame. A daemon that never
/// stops talking still lets something be drawn.
fn take_waiting(app: &mut App, told: &mut Receiver<Message>) {
    for _ in 0..QUEUE {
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
