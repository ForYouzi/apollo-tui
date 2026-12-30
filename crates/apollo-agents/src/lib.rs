//! What Apollo TUI and the Apollo app know about coding agents: their names and marks, how to find
//! one among the processes of a terminal, what its screen says, and the names people gave them.
//!
//! Nothing here draws, waits, calls core or touches a file. The agent can run on another machine and
//! on another system than this program, so paths are text and the system is a value ([`Os`]).

mod agent;
pub mod hooks;
mod jobs;
pub mod names;
pub mod processes;
pub mod resume;
#[cfg(feature = "screen")]
pub mod rules;

pub use agent::{Agent, AgentState, Os};
pub use jobs::*;
pub use processes::is_shell;
pub use resume::Conversation;
