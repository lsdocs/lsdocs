//! Starting, supervising and talking to lsdocs plugins.
//!
//! A plugin runs in-process (a [`Builtins`] entry) or as a child process
//! over stdio or a pipe. [`PluginClient`] starts one, completes the
//! `initialize` handshake, records what it declares, sends it requests and
//! stops it; requests it makes of the host (`host/parse`, logs, progress,
//! diagnostics) are answered here too.
//!
//! The build pipeline that decides which plugin gets which request is in
//! `lsdocs-host`; this crate is what a front end needs to load a project's
//! plugins without building.

pub mod collections;
pub mod command;
pub mod definitions;
mod draw;
mod error;
mod formats;
pub mod graph;
mod plugin;
mod plugins;
pub mod prefix;
mod project;

pub use error::PluginError;
pub use formats::FormatPlan;
pub use plugin::{Builtins, PluginClient, default_concurrency};
pub use plugins::Plugins;
pub use project::{config_dir, discover, initialize_params};
