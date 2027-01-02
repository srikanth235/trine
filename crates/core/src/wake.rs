//! Waking the owner's own agent when something stays broken.
use serde::{Deserialize, Serialize};

/// Agents that Trine knows how to run without anyone watching.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Tool {
    Claude,
    Opencode,
    Pi,
}
/// What `trine woken` is given to run.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Job {
    /// Or else `command`.
    pub tool: Option<Tool>,
    /// A program and its arguments. The prompt is added as the last one.
    pub command: Vec<String>,
    /// Trine's own words only: nothing that an app or an agent wrote.
    pub prompt: String,
}
/// The agent that Trine wakes is called this. Nobody else can be.
pub const AGENT: &str = "wake";
