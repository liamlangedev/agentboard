//! AgentBoard core: the single implementation of board rules, shared by the
//! GUI, the CLI and the tmux runner.

pub mod advisory;
pub mod authority;
pub mod board;
pub mod binding;
pub mod boardstate;
pub mod candidate;
pub mod bridge;
pub mod challenge;
pub mod cage;
pub mod config;
pub mod db;
pub mod devices;
pub mod doctor;
pub mod error;
pub mod export;
pub mod git;
pub mod hermes;
pub mod ids;
pub mod messages;
pub mod needsyou;
pub mod model;
pub mod omp;
pub mod overview;
pub mod procinfo;
pub mod proposals;
pub mod reports;
pub mod review;
pub mod runner;
pub mod runs;
pub mod sha256;
pub mod terminal;
pub mod tmux;
pub mod util;

pub use board::Board;
pub use config::Config;
pub use error::{AbError, AbResult};
pub use authority::{ConfirmationPreview, HumanConfirmation};
