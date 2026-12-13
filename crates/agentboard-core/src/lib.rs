//! AgentBoard core: the single implementation of board rules, shared by the
//! GUI, the CLI and the tmux runner.

pub mod advisory;
pub mod batchpreview;
pub mod board;
pub mod binding;
pub mod boardstate;
pub mod candidate;
pub mod bridge;
pub mod challenge;
pub mod chat;
pub mod cage;
pub mod config;
pub mod db;
pub mod devices;
pub mod doctor;
pub mod error;
pub mod evidence;
pub mod export;
pub mod git;
pub mod ids;
pub mod messages;
pub mod needsyou;
pub mod model;
pub mod omp;
pub mod overview;
pub mod procinfo;
pub mod proposals;
pub mod recipe;
pub mod recipe_run;
pub mod reports;
pub mod review;
pub mod runner;
pub mod runs;
pub mod sha256;
pub mod sources;
pub mod terminal;
pub mod transcript;
pub mod tmux;
pub mod usage;
pub mod util;
pub mod visibility;

pub use board::Board;
pub use config::Config;
pub use error::{AbError, AbResult};
