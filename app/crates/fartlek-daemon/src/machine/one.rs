//! One Linux machine and its network, in a process of their own.

use std::fmt;
use std::io::{self, BufRead, Read};
use std::os::fd::AsFd;
use std::path::PathBuf;

use fartlek_gateway::{GUEST_MAC, Internet, serve};
use fartlek_platform::{MachineSpec, Platform, ProcessIds, own_addresses};
use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
use serde::{Deserialize, Serialize};
use tokio::net::UnixDatagram;

/// As many files as the gateway may ever have open, and some more.
const OPEN_FILES: u64 = 2048;

/// What the service's process writes to this one's standard input, as one line. It then keeps that
/// open, and this process ends when it is closed: no machine goes on without somebody who keeps its
/// time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Order {
    pub kernel: PathBuf,
    pub initrd: PathBuf,
    pub cpus: u32,
    pub memory: u64,
    pub disk: PathBuf,
    pub settings: PathBuf,
    /// Whether the machine is for x64, and so is given the translator (LNX-63).
    #[serde(default)]
    pub translator: bool,
}

/// The guest's first disk is its whole system. Its kernel says only what is wrong, so that the console
/// has little but what GitHub's runner prints.
const COMMAND_LINE: &str = "root=/dev/vda rw console=hvc0 loglevel=3 systemd.show_status=false \
                            systemd.log_target=journal";

/// Runs the machine that standard input describes, until it ends. What the guest prints goes to
/// standard output, and what this process has to say to standard error.
pub fn run_one(platform: &Platform) -> u8 {
    match try_to_run(platform) {
        Ok(()) => 0,
        Err(why) => {
            say(format_args!("The Linux machine ended, because {why}."));
            1
        }
    }
}

#[allow(clippy::print_stderr, reason = "the other process reads it")]
fn say(what: fmt::Arguments<'_>) {
    eprintln!("{what}");
}

fn try_to_run(platform: &Platform) -> Result<(), String> {
    if ProcessIds::current().is_root() {
        return Err("it would run as root, which Fartlek never allows".to_owned());
    }
    let order = read_order(io::stdin().lock()).map_err(|error| error.to_string())?;
    std::thread::spawn(|| {
        // Nothing more comes. This returns when the other process is gone.
        let _ = io::stdin().lock().read(&mut [0]);
        std::process::exit(1);
    });
    allow_files().map_err(|error| format!("it may not open enough files: {error}"))?;
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .and_then(|runtime| runtime.block_on(both(platform, order)))
        .map_err(|error| error.to_string())
}

fn read_order(mut input: impl BufRead) -> io::Result<Order> {
    let mut line = String::new();
    input.read_line(&mut line)?;
    Ok(serde_json::from_str(&line)?)
}

fn allow_files() -> io::Result<()> {
    let Rlimit { current, maximum } = getrlimit(Resource::Nofile);
    if current.is_none_or(|current| current >= OPEN_FILES) {
        return Ok(());
    }
    let current = Some(maximum.map_or(OPEN_FILES, |maximum| maximum.min(OPEN_FILES)));
    Ok(setrlimit(Resource::Nofile, Rlimit { current, maximum })?)
}

/// Runs the machine and its gateway. When one of them ends, so does the other, because this process
/// does (LNX-22).
async fn both(platform: &Platform, order: Order) -> io::Result<()> {
    let (ours, guest) = UnixDatagram::pair()?;
    enlarge(&ours)?;
    enlarge(&guest)?;
    let machine = MachineSpec {
        kernel: order.kernel,
        initrd: order.initrd,
        command_line: COMMAND_LINE.to_owned(),
        cpus: order.cpus,
        memory: order.memory,
        disk: order.disk,
        settings: order.settings,
        network: guest.into_std()?.into(),
        network_address: GUEST_MAC,
        translator: order.translator,
        console: io::stdout().as_fd().try_clone_to_owned()?,
    };
    let gateway = serve(ours, Internet::new(own_addresses), |refused| {
        say(format_args!(
            "The machine's gateway refused a connection to {}, because {}.",
            refused.to, refused.why
        ));
    });
    tokio::select! {
        ended = platform.machines.run(machine) => ended.map_err(io::Error::other),
        broken = tokio::spawn(gateway) => {
            let why = broken.map_or_else(|gone| gone.to_string(), |error| error.to_string());
            Err(io::Error::other(format!("its network broke: {why}")))
        }
    }
}

/// Makes room for many frames in the socket. What Apple's documentation asks for: more for what is
/// received than for what is sent.
fn enlarge(socket: &UnixDatagram) -> io::Result<()> {
    rustix::net::sockopt::set_socket_send_buffer_size(socket, 1 << 20)?;
    Ok(rustix::net::sockopt::set_socket_recv_buffer_size(
        socket,
        4 << 20,
    )?)
}
