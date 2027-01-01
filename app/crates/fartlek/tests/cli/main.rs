//! The CLI, and the daemon behind it, as a person or a script meets them: the program itself,
//! run against a simulated daemon. See `harness/mod.rs` for how to add a test.

mod harness;

mod accounts;
mod adding;
mod applying;
mod auth;
mod completions;
mod config;
mod daemon;
mod delights;
mod desktops;
mod doctor;
mod environment;
mod errors;
mod exporting;
mod fallback;
mod findings;
mod following;
mod homes;
mod jobs;
mod labels;
mod linux;
mod logs;
mod mac;
mod mac_xcode;
mod metrics;
mod missed;
mod operations;
mod organisations;
mod output;
mod pools;
mod reconciling;
mod removing;
mod repairing;
mod runners;
mod running;
mod service;
mod setup;
mod shim;
mod simulation;
mod storage;
mod tui;
mod unplugged;
mod variables;
mod version;
