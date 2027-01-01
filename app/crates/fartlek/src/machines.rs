//! What the machines of a Linux runner may use, as commands take it and show it (LNX-3).

use std::time::Duration;

use clap::Args;
use fartlek_api::runners::v1 as api;
use fartlek_core::runner::{Mac, Machine, MachineLimits, parse_size, size_in_words};
use fartlek_core::{Invalid, exact_duration, parse_duration};
use serde::Serialize;

use crate::daemon::Client;

/// What a person asks for. Whatever they leave out follows from the Mac.
#[derive(Args)]
#[command(next_help_heading = "For Linux runners")]
pub struct MachineArgs {
    /// How many processor cores each machine gets. Without this, half of the Mac's.
    #[arg(long, value_name = "NUMBER")]
    cpus: Option<u32>,

    /// How much memory each machine gets, such as `8GB`. Without this, a quarter of the Mac's. Those
    /// that run a job get at most half of it together, and the jobs of others wait on GitHub.
    #[arg(long, value_name = "SIZE")]
    memory: Option<String>,

    /// How large the disk of each machine is. Without this, `60GB`. A job takes only as much of it as it
    /// writes.
    #[arg(long, value_name = "SIZE")]
    disk: Option<String>,

    /// How long a job may take before its machine is stopped, such as `6h`. Without this, `24h`.
    #[arg(long, value_name = "DURATION")]
    time_limit: Option<String>,
}

impl MachineArgs {
    pub fn is_empty(&self) -> bool {
        let Self {
            cpus,
            memory,
            disk,
            time_limit,
        } = self;
        cpus.is_none() && memory.is_none() && disk.is_none() && time_limit.is_none()
    }

    /// What was asked for, in place of what there was. The daemon checks it against the Mac.
    pub fn wanted(&self, before: Machine) -> Result<Machine, Invalid> {
        let size = |field, text: &Option<String>, before| match text {
            Some(text) => parse_size(field, text).map(Some),
            None => Ok(before),
        };
        let time_limit = match &self.time_limit {
            None => before.time_limit,
            Some(text) => Some(parse_duration(text).ok_or_else(|| Invalid {
                field: "time_limit",
                why: format!("{text:?} is not a length of time"),
                next: "Write it like `6h` or `90m`.".to_owned(),
            })?),
        };
        let wanted = Machine {
            cpus: self.cpus.or(before.cpus),
            memory: size("memory", &self.memory, before.memory)?,
            disk: size("disk", &self.disk, before.disk)?,
            time_limit,
        };
        wanted.check()?;
        Ok(wanted)
    }
}

/// What was asked for the machines of a Linux runner, as `--json` prints it. What is `null` follows from
/// the Mac.
#[derive(Clone, Copy, Serialize)]
pub struct Entry {
    pub cpus: Option<u32>,
    /// In bytes, like `disk`.
    pub memory: Option<u64>,
    pub disk: Option<u64>,
    pub time_limit_seconds: Option<u64>,
}

impl Entry {
    pub fn new(machine: api::Machine) -> Self {
        let machine = from_daemon(machine);
        Self {
            cpus: machine.cpus,
            memory: machine.memory,
            disk: machine.disk,
            time_limit_seconds: machine.time_limit.map(|limit| limit.as_secs()),
        }
    }

    pub fn machine(self) -> Machine {
        Machine {
            cpus: self.cpus,
            memory: self.memory,
            disk: self.disk,
            time_limit: self.time_limit_seconds.map(Duration::from_secs),
        }
    }
}

fn from_daemon(machine: api::Machine) -> Machine {
    let limit = machine.time_limit.and_then(|limit| limit.try_into().ok());
    Machine {
        cpus: Some(machine.cpus).filter(|cpus| *cpus > 0),
        memory: Some(machine.memory).filter(|memory| *memory > 0),
        disk: Some(machine.disk).filter(|disk| *disk > 0),
        time_limit: limit,
    }
}

/// `None` if nothing was asked for.
pub fn for_daemon(machine: Machine) -> Option<api::Machine> {
    (machine != Machine::default()).then(|| api::Machine {
        cpus: machine.cpus.unwrap_or_default(),
        memory: machine.memory.unwrap_or_default(),
        disk: machine.disk.unwrap_or_default(),
        time_limit: machine.time_limit.and_then(|limit| limit.try_into().ok()),
    })
}

/// What the daemon's Mac has.
pub fn mac(client: &Client) -> Mac {
    Mac {
        cores: client.info.processor_cores,
        memory: client.info.memory,
    }
}

/// What each machine gets on the daemon's Mac.
pub fn in_words(machine: Machine, client: &Client) -> String {
    let MachineLimits {
        cpus,
        memory,
        disk,
        time_limit,
    } = machine.limits(mac(client));
    let cores = if cpus == 1 { "core" } else { "cores" };
    format!(
        "{cpus} {cores}, {} of memory, a disk of {} and {} for a job",
        size_in_words(memory),
        size_in_words(disk),
        exact_duration(time_limit),
    )
}
