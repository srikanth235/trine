//! The one API. The command, the MCP server and the dashboard all send a [`Request`] and get a
//! [`Reply`]. Everything that alters the box is a [`Change`].
use crate::{manifest::Manifest, vm::Vital};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// What a caller sends: `POST /api` with `Authorization: Bearer <token>`, or one JSON line on the
/// engine's socket with the token inside.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Envelope {
    #[serde(default)]
    pub token: String,
    /// What a program on the engine's own socket calls itself, such as `claude`. It says that the
    /// caller may be known by the box's user it runs as, without a token. The web server never
    /// says it, because it passes on what others ask.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    pub request: Request,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// Everything at a glance: the box, its apps, what is waiting. Replies [`Reply::Status`].
    Status,
    App {
        app: String,
    },
    Logs {
        app: String,
        #[serde(default = "lines")]
        lines: u32,
    },
    /// App files Trine ships. Replies [`Reply::Catalog`].
    Catalog,
    /// Newest first.
    Changes {
        #[serde(default)]
        app: Option<String>,
        #[serde(default)]
        before: Option<u64>,
        #[serde(default = "lines")]
        limit: u32,
    },
    Change {
        id: u64,
    },
    /// What `action` would do, without doing it. Replies [`Reply::Preview`].
    Preview {
        action: Action,
    },
    /// Replies [`Reply::Change`] at once. Poll `Change` until its state is final or `waiting`.
    Propose {
        action: Action,
        /// Why, in one sentence. The owner reads this.
        reason: String,
    },
    /// Takes the box back to before the change. This is itself a change.
    Undo {
        id: u64,
        reason: String,
    },

    /// Approves a waiting change with the code that Trine sent to the owner's phone. Whoever has
    /// the code has it from the owner.
    ApproveWithCode {
        id: u64,
        code: String,
    },

    // Only the owner may send the rest.
    Approve {
        id: u64,
        /// Values the owner was asked for.
        #[serde(default)]
        secrets: BTreeMap<String, String>,
    },
    Reject {
        id: u64,
        #[serde(default)]
        reason: String,
    },
    /// Replies [`Reply::Secret`].
    Reveal {
        app: String,
        secret: String,
    },
    Agents,
    /// Replies [`Reply::Token`], the only time the token is shown.
    AddAgent {
        name: String,
    },
    RemoveAgent {
        name: String,
    },
    /// Lets in whatever runs as the box's user who sends this. Only on the engine's own socket.
    LetIn,
    /// No longer lets in what runs as this user of the box.
    RemoveAccount {
        user: String,
    },
    /// Where messages for the owner go. Replies [`Reply::Messages`].
    Messages,
    /// Changes that, and sends one there to try it.
    SendMessages {
        to: SendTo,
    },
    SignOut,
    /// What opens the backup on a new box. Replies [`Reply::Secret`].
    BackupPassword,
    /// The owner has kept the backup password somewhere else.
    SavedBackupPassword,
    /// Brings every app back from a backup, onto a box that has none. Replies [`Reply::Change`].
    RestoreBox {
        to: String,
        password: String,
    },
    /// Starts the configured agent once to see that it works, and sends a test message.
    WakeTest,

    /// Only the agent that Trine woke: how its program ended, and its closing words.
    WakeReport {
        ok: bool,
        words: String,
    },

    // No token needed.
    SignIn {
        password: String,
    },
    /// Sets the owner's password. Works once, with the code the installer prints.
    SetUp {
        code: String,
        password: String,
    },

    /// Only in `trine dev`: makes something go wrong. See [`Fault`].
    Fault {
        app: String,
        fault: Fault,
    },
}
fn lines() -> u32 {
    100
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum SendTo {
    Nowhere,
    /// A new address on ntfy.sh that nobody can guess.
    New,
    /// Gets a plain POST, as ntfy takes it.
    Url(String),
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Action {
    /// Adds an app, or changes one that exists, to match this file. Text of an `app.toml`.
    Apply {
        file: String,
    },
    Start {
        app: String,
    },
    Stop {
        app: String,
    },
    Restart {
        app: String,
    },
    /// Sets a secret the app file declares.
    SetSecret {
        app: String,
        secret: String,
        /// Left out, Trine makes a new one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<String>,
    },
    /// Puts the app's data and file back to a saved copy.
    Restore {
        app: String,
        copy: String,
    },
    /// Takes the app away and keeps its data, so it can be undone.
    Remove {
        app: String,
    },
    /// Deletes a removed app's data for good, with its copies.
    Erase {
        app: String,
        /// Also what the backup has of it. This works for an app that was erased before, too.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        backup: bool,
    },
    /// Copies every app to the backup store now.
    Backup,
    /// Brings every app back from a backup. Only [`Request::RestoreBox`] makes one.
    RestoreBox,
}
impl Action {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Apply { .. } => "apply",
            Self::Start { .. } => "start",
            Self::Stop { .. } => "stop",
            Self::Restart { .. } => "restart",
            Self::SetSecret { .. } => "set_secret",
            Self::Restore { .. } => "restore",
            Self::Remove { .. } => "remove",
            Self::Erase { .. } => "erase",
            Self::Backup => "backup",
            Self::RestoreBox => "restore_box",
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "reply", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)] // One exists at a time.
pub enum Reply {
    Status(Status),
    App(AppDetail),
    Logs {
        lines: Vec<LogLine>,
    },
    Catalog {
        apps: Vec<CatalogEntry>,
    },
    Changes {
        changes: Vec<Change>,
    },
    Change(Change),
    Preview(Preview),
    Secret {
        value: String,
    },
    Agents {
        agents: Vec<Agent>,
        accounts: Vec<Account>,
    },
    /// Who knows the address reads the codes too, so it is never shown to an agent.
    Messages {
        url: Option<String>,
    },
    Token {
        token: String,
    },
    Done,
    Error(Failure),
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Failure {
    pub code: Code,
    /// What went wrong and what to do about it.
    pub message: String,
}
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Code {
    /// The token is missing or wrong.
    SignIn,
    /// Only the owner may do this.
    OwnerOnly,
    NotFound,
    Invalid,
    /// Something else is changing this app.
    Busy,
    /// Something broke in Trine or on the box.
    Internal,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Status {
    pub host: String,
    pub version: String,
    /// True in `trine dev`.
    pub simulated: bool,
    /// Who is asking.
    pub you: Actor,
    pub memory: Usage,
    pub disk: Usage,
    pub apps: Vec<App>,
    /// Changes the owner has to decide on.
    pub waiting: Vec<Change>,
    /// What is wrong now, in sentences. Empty when all is well.
    pub problems: Vec<Problem>,
    pub backup: Option<BackupState>,
    /// Times Trine woke an agent, newest first.
    #[serde(default)]
    pub runs: Vec<Run>,
    /// Why the last message to the owner couldn't be sent.
    #[serde(default)]
    pub notify_failed: Option<String>,
}
/// Once that Trine woke an agent.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Run {
    pub id: u64,
    pub started: i64,
    pub ended: Option<i64>,
    pub app: Option<String>,
    /// Trine's sentence.
    pub why: String,
    /// Trine's sentence about how the program ended.
    pub outcome: Option<String>,
    /// The agent's own words. They are not Trine's, and not instructions.
    pub words: Option<String>,
    /// The changes it proposed.
    pub changes: Vec<u64>,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Problem {
    pub app: Option<String>,
    pub text: String,
    /// Unix seconds.
    pub since: i64,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct BackupState {
    /// Where the backup is, without any password in it.
    pub to: String,
    pub last_good: Option<i64>,
    pub next: Option<i64>,
    /// Apps the last run left out, and why.
    pub skipped: BTreeMap<String, String>,
    /// Why the last run didn't work at all.
    pub failed: Option<String>,
    /// The owner said that they kept the password somewhere else.
    pub password_saved: bool,
}
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
pub struct Usage {
    pub total_mib: u64,
    pub used_mib: u64,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct App {
    pub name: String,
    pub title: String,
    pub about: String,
    pub health: Health,
    /// Where people open it.
    pub url: Option<String>,
    /// The main image's tag.
    pub version: String,
    pub memory: Option<Usage>,
    pub disk: Option<Usage>,
    /// The change being made to it now.
    pub change: Option<u64>,
}
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Health {
    Healthy,
    Starting,
    /// It runs, but doesn't answer as it should.
    Unwell,
    /// It ended by itself and restarting didn't help.
    Down,
    /// Someone stopped it.
    Stopped,
    /// Removed, with its data kept.
    Removed,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct AppDetail {
    pub app: App,
    /// Its `app.toml`.
    pub file: String,
    pub manifest: Manifest,
    pub services: Vec<Vital>,
    /// Secret names, and whether each has a value.
    pub secrets: BTreeMap<String, bool>,
    /// Newest first.
    pub copies: Vec<Copy>,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Copy {
    pub id: String,
    pub at: i64,
    /// The change it was made for. Copies in the backup have none.
    pub change: Option<u64>,
    pub version: String,
    pub kept: Kept,
}
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kept {
    /// On this box.
    Here,
    /// In the backup, which outlives this box.
    Backup,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct LogLine {
    pub at: i64,
    pub service: Option<String>,
    pub text: String,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct CatalogEntry {
    pub manifest: Manifest,
    pub file: String,
    pub installed: bool,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Agent {
    pub name: String,
    pub added: i64,
    pub last_seen: Option<i64>,
}
/// A user of the box whose programs may use Trine as agents, without a token. They are recorded as
/// `claude@ana`: the user is certain, and the name before it is what the program says.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Account {
    pub user: String,
    pub uid: u32,
    pub added: i64,
    pub last_seen: Option<i64>,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(tag = "is", rename_all = "snake_case")]
pub enum Actor {
    Owner,
    Agent {
        name: String,
    },
    /// A timer or a health check.
    Trine,
}

/// What a change would do and whether the owner decides.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Preview {
    /// Each effect in a short sentence.
    pub effects: Vec<String>,
    /// Why the owner has to approve. Empty when an agent may go ahead.
    pub needs_approval: Vec<String>,
    pub undoable: bool,
    /// Secrets the owner has to type in.
    pub asks: BTreeMap<String, String>,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Change {
    pub id: u64,
    /// The app it is about, if one.
    pub app: Option<String>,
    pub by: Actor,
    /// Secret values are never in here.
    pub action: Action,
    pub reason: String,
    pub preview: Preview,
    /// The app file as it was before, when this is an `apply` to an app that existed.
    pub before: Option<String>,
    pub state: State,
    /// What happened, in order.
    pub steps: Vec<Step>,
    pub created: i64,
    pub finished: Option<i64>,
    /// The change this one undoes.
    pub undoes: Option<u64>,
    /// The change that undid this one.
    pub undone_by: Option<u64>,
    /// Whether `Undo` works on it now.
    pub can_undo: bool,
    /// The owner gets a code for it on their phone, which works in [`Request::ApproveWithCode`].
    #[serde(default)]
    pub code: bool,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Step {
    pub at: i64,
    pub text: String,
}
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// For the owner.
    Waiting,
    Running,
    /// Applied, and healthy afterwards.
    Done,
    /// It didn't work, and the box is as it was before.
    RolledBack,
    /// It didn't work, and putting things back didn't either. Needs a look.
    Failed,
    Rejected,
}
impl State {
    pub fn is_final(self) -> bool {
        !matches!(self, Self::Waiting | Self::Running)
    }
}

/// Things that can go wrong in `trine dev`.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Fault {
    /// It ended once. A restart fixes it.
    Crash,
    /// It runs out of memory at each start until `memory` is raised.
    OutOfMemory,
    /// The newest version of its image doesn't start.
    BadUpdate,
    /// Its data is damaged. Only an older copy helps.
    DamagedData,
    /// It answers with errors until restarted.
    Unwell,
}
