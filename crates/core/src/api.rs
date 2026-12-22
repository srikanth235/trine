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

    /// An agent passes on that the owner approved a waiting change in the agent's own app. `allows`
    /// has to be that of the change, so that the owner saw Trine's words and not the agent's.
    ApproveInChat {
        id: u64,
        allows: String,
    },
    /// The same for what isn't a change to an app: showing a secret, and who is let in. Without
    /// `allows`, does nothing and replies what to pass there, as [`Reply::Allows`].
    InChat {
        action: Action,
        #[serde(default)]
        allows: Option<String>,
    },
    /// An agent may turn down what agents asked for.
    Reject {
        id: u64,
        #[serde(default)]
        reason: String,
    },
    Agents,

    // Only the owner may send the rest.
    Approve {
        id: u64,
        /// Values the owner was asked for.
        #[serde(default)]
        secrets: BTreeMap<String, String>,
    },
    /// Replies [`Reply::Secret`].
    Reveal {
        app: String,
        secret: String,
    },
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

    // Only [`Request::InChat`] makes the rest, so that they are on record.
    /// Tells an agent a secret that Trine made.
    ShowSecret {
        app: String,
        secret: String,
    },
    ShowBackupPassword,
    /// The owner has kept the backup password somewhere else.
    KeptBackupPassword,
    /// Makes a token for another agent.
    AddAgent {
        name: String,
    },
    /// `@ana` for all agents of that user of the box.
    RemoveAgent {
        name: String,
    },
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
            Self::ShowSecret { .. } => "show_secret",
            Self::ShowBackupPassword => "show_backup_password",
            Self::KeptBackupPassword => "kept_backup_password",
            Self::AddAgent { .. } => "add_agent",
            Self::RemoveAgent { .. } => "remove_agent",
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
    /// What the owner allows, in Trine's words.
    Allows {
        allows: String,
    },
    Secret {
        value: String,
    },
    Agents {
        agents: Vec<Agent>,
        accounts: Vec<Account>,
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
    /// What the owner allows with it, for [`Request::ApproveInChat`]. Absent when only the owner's
    /// own approval in the dashboard will do.
    #[serde(default)]
    pub allows: Option<String>,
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
