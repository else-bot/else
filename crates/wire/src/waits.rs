use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize, de};
use uuid::Uuid;

wire_state! {
    pub enum JobStatus {
        Starting = "starting",
        Running = "running",
        Cancelling = "cancelling",
        Completed = "completed",
        Failed = "failed",
        Cancelled = "cancelled",
        Lost = "lost",
    }
    _ => Other(String)
}

wire_state! {
    /// Where a waited-on job runs.
    pub enum JobPlace {
        /// The bot's own computer.
        Computer = "computer",
        /// The owner's machine, where else.bot runs.
        Host = "host",
    }
    _ => Other(String)
}

wire_state! {
    /// Whether a wait still watches the event that wakes it.
    pub enum EventWatch {
        Watching = "watching",
        /// The server skipped events, so status checks run until one sees
        /// the job still running.
        Gap = "gap",
        /// The subscription failed; only status checks wake the bot.
        Dropped = "dropped",
    }
    _ => Other(String)
}

/// The MCP event that wakes a wait before its next status check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpWaitEvent {
    pub name: String,
    pub status: EventWatch,
}

/// A job in an installed MCP that a waiting turn rechecks until it ends.
/// A pending wait is the only hold of its attempt. The details are absent
/// from older servers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpWait {
    pub id: Uuid,
    pub mcp_id: String,
    #[serde(default)]
    pub tool: String,
    /// What the bot waits for, in its own words.
    #[serde(default)]
    pub purpose: String,
    /// Where the status sits in each check's result, as a JSON pointer.
    #[serde(default)]
    pub status_pointer: String,
    #[serde(default)]
    pub interval_seconds: i64,
    #[serde(default, deserialize_with = "timestamp")]
    pub deadline_at: Option<String>,
    #[serde(default)]
    pub checks: i64,
    /// The job's status in the last check, when it was readable.
    #[serde(default)]
    pub last_status: Option<String>,
    #[serde(default)]
    pub last_result: Option<String>,
    /// The event that wakes the bot sooner, when it watches one.
    #[serde(default)]
    pub event: Option<McpWaitEvent>,
    #[serde(default, deserialize_with = "timestamp")]
    pub created_at: Option<String>,
}

/// A background job, in the bot's computer or on the owner's machine, that
/// a waiting turn continues after. A pending wait is the only hold of its
/// attempt. The details are absent from older servers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComputerJobWait {
    pub id: Uuid,
    pub job_id: Uuid,
    #[serde(default)]
    pub command: String,
    /// What the bot said the job is for. Absent for jobs started without
    /// one and from older servers.
    #[serde(default)]
    pub purpose: Option<String>,
    #[serde(default)]
    pub job_status: Option<JobStatus>,
    #[serde(default, deserialize_with = "timestamp")]
    pub created_at: Option<String>,
    /// Absent from older servers, whose job waits are all in the computer.
    #[serde(default)]
    pub place: Option<JobPlace>,
    /// The last lines of the job's output, when it printed any.
    #[serde(default)]
    pub output: Option<String>,
    /// When the job started, which can be before the wait.
    #[serde(default, deserialize_with = "timestamp")]
    pub job_started_at: Option<String>,
}

fn timestamp<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    let value = Option::<String>::deserialize(deserializer)?;
    if let Some(text) = &value {
        text.parse::<DateTime<Utc>>().map_err(de::Error::custom)?;
    }
    Ok(value)
}
