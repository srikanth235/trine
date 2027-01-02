//! The API's answers as short text, for a person or a model. No text here says what to do next:
//! the commands and the woken agent's tools put that differently.
use std::{
    collections::BTreeMap,
    fmt::Write,
    io::IsTerminal,
    sync::LazyLock,
    time::{SystemTime, UNIX_EPOCH},
};
use trine_core::{
    api::{
        self, Actor, AddressState, AppDetail, BackupState, CatalogEntry, Change, Health, Kept,
        LogLine, Person, Place, PlaceKind, Preview, Reply, SharedFolder, State, Status, Step, Told,
        Usage, their_phone,
    },
    host::Drive,
    manifest::Role,
};

/// Colours only for a person: never into a pipe.
static COLOUR: LazyLock<bool> = LazyLock::new(|| {
    std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
});
/// `text` is already padded, because the codes would count as width.
fn paint(code: &str, text: String) -> String {
    if *COLOUR && !code.is_empty() {
        format!("\x1b[{code}m{text}\x1b[0m")
    } else {
        text
    }
}
/// Text from apps and other callers. Control codes could rewrite what is on a terminal.
pub fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            // A colour code: `ESC [ numbers letter`.
            if chars.next_if_eq(&'[').is_some() {
                while chars.next_if(|c| !c.is_ascii_alphabetic()).is_some() {}
                chars.next();
            }
        } else if c == '\t' {
            out.push(' ');
        } else if !c.is_control() {
            out.push(c);
        }
    }
    out
}
/// Like [`clean`], line by line.
pub fn clean_lines(text: &str) -> String {
    text.lines().map(clean).collect::<Vec<_>>().join("\n")
}
fn short(text: &str, max: usize) -> String {
    let text = clean(text);
    match text.char_indices().nth(max) {
        Some((end, _)) => format!("{}… ({} more)", &text[..end], text[end..].chars().count()),
        None => text,
    }
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}
fn ago(at: i64) -> String {
    match now() - at {
        s if s < 60 => "just now".into(),
        s if s < 3600 => format!("{}m ago", s / 60),
        s if s < 172_800 => format!("{}h ago", s / 3600),
        s => format!("{}d ago", s / 86400),
    }
}
/// UTC, as `2026-12-01` and `09:30:00`.
fn date_time(at: i64) -> (String, String) {
    let (days, s) = (at.div_euclid(86400), at.rem_euclid(86400));
    // Howard Hinnant's `civil_from_days`.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (day, month) = (
        doy - (153 * mp + 2) / 5 + 1,
        if mp < 10 { mp + 3 } else { mp - 9 },
    );
    let year = yoe + era * 400 + i64::from(month <= 2);
    (
        format!("{year}-{month:02}-{day:02}"),
        format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60),
    )
}
fn size(mib: u64) -> String {
    if mib < 1024 {
        format!("{mib}M")
    } else if mib < 1000 * 1024 {
        format!("{:.1}G", mib as f64 / 1024.0)
    } else {
        format!("{:.1}T", mib as f64 / 1_048_576.0)
    }
}
fn usage(usage: &Option<Usage>) -> String {
    usage.as_ref().map_or("-".into(), |u| {
        format!("{} of {}", size(u.used_mib), size(u.total_mib))
    })
}

/// Aligned columns. The last one isn't padded. Cells in `bad` rows' second column are coloured.
fn table(rows: &[Vec<String>], indent: &str, colours: impl Fn(usize) -> &'static str) -> String {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let widths: Vec<usize> = (0..columns)
        .map(|c| {
            rows.iter()
                .filter_map(|r| r.get(c))
                .map(|v| v.chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    let mut out = String::new();
    for (i, row) in rows.iter().enumerate() {
        let mut line = String::from(indent);
        for (c, cell) in row.iter().enumerate() {
            let last = c + 1 == row.len();
            let width = if last { 0 } else { widths[c] };
            let text = format!("{cell:width$}");
            line.push_str(&if c == 1 {
                paint(colours(i), text)
            } else {
                text
            });
            if !last {
                line.push_str("  ");
            }
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

pub fn health(health: Health) -> &'static str {
    match health {
        Health::Healthy => "healthy",
        Health::Starting => "starting",
        Health::Unwell => "unwell",
        Health::Down => "down",
        Health::Stopped => "stopped",
        Health::Removed => "removed",
    }
}
fn health_colour(health: Health) -> &'static str {
    match health {
        Health::Healthy => "32",
        Health::Starting => "33",
        Health::Unwell | Health::Down => "31",
        Health::Stopped | Health::Removed => "2",
    }
}
pub fn state(state: State) -> &'static str {
    match state {
        State::Waiting => "waiting for the owner",
        State::Running => "running",
        State::Done => "done",
        State::RolledBack => "rolled back",
        State::Failed => "failed",
        State::Rejected => "rejected",
    }
}
fn state_colour(state: State) -> &'static str {
    match state {
        State::Done => "32",
        State::Waiting | State::Running => "33",
        State::RolledBack | State::Failed => "31",
        State::Rejected => "2",
    }
}
fn actor(actor: &Actor) -> String {
    match actor {
        Actor::Owner { phone: None } => "the owner".into(),
        Actor::Owner { phone: Some(phone) } => format!("the owner on {}", their_phone(phone)),
        Actor::Agent { name } => format!("agent {name}"),
        Actor::Trine => "Trine".into(),
    }
}
/// `None` for one that has nothing to read.
pub fn reply(reply: &Reply) -> Option<String> {
    Some(match reply {
        Reply::Status(s) => status(s),
        Reply::Report { data } => serde_json::to_string_pretty(data).ok()?,
        Reply::Drives { drives } => self::drives(drives),
        Reply::App(detail) => app(detail),
        Reply::Logs { lines } => logs(lines),
        Reply::Changes { changes } => self::changes(changes),
        Reply::Change(c) => change(c),
        Reply::Preview(p) => preview(p),
        Reply::Catalog { apps } => catalog(apps),
        Reply::Agents { places } => self::places(places),
        Reply::People {
            people,
            there,
            opens,
            ..
        } => self::people(people, *there, opens),
        Reply::Told(t) => told(t, false),
        Reply::Token { .. }
        | Reply::Mine { .. }
        | Reply::Joined(_)
        | Reply::Door(_)
        | Reply::News { .. }
        | Reply::Done
        | Reply::Error(_) => return None,
    })
}
/// With the ids that `trine restore` takes, because nothing else shows them.
fn shared_folders(out: &mut String, folders: &[SharedFolder]) {
    if folders.is_empty() {
        return;
    }
    out.push_str("\nShared folders\n");
    for folder in folders {
        let used = folder.used_mib.map(size);
        let room = match used {
            Some(used) => format!("{used} of {}", size(folder.size_mib)),
            None => size(folder.size_mib),
        };
        let apps = folder.apps.iter().map(|(app, write)| match write {
            true => format!("{app} may change it"),
            false => format!("{app} may read it"),
        });
        let mut apps = apps.collect::<Vec<_>>().join(", ");
        if apps.is_empty() {
            apps = "no app has it".into();
        }
        let copies = folder.copies.iter();
        let copies: Vec<_> = copies
            .map(|c| format!("{} ({})", c.id, ago(c.at)))
            .collect();
        let backup = match (folder.left_out, copies.is_empty()) {
            (true, _) => "left out of the backup".into(),
            (false, true) => "not in a backup yet".into(),
            (false, false) => format!("in the backup: {}", copies.join(", ")),
        };
        let _ = writeln!(out, "  {}, {room}. {apps}. {backup}.", folder.name);
    }
}
pub fn status(s: &Status) -> String {
    let mut out = format!(
        "{}{}, Trine {}. You are {}.\nMemory {}, disk {}\n",
        s.host,
        if s.simulated { " (simulated)" } else { "" },
        s.version,
        actor(&s.you),
        usage(&Some(s.memory)),
        usage(&Some(s.disk)),
    );
    address(&mut out, &s.address);
    backup(&mut out, s.backup.as_ref());
    if s.apps.is_empty() {
        out.push_str("\nNo apps yet.\n");
    } else {
        let mut rows = vec![
            ["APP", "HEALTH", "VERSION", "MEMORY", "DISK", "ADDRESS"]
                .map(String::from)
                .to_vec(),
        ];
        rows.extend(s.apps.iter().map(|a| {
            vec![
                a.name.clone(),
                match a.change {
                    Some(id) => format!("{}, change {id} runs", health(a.health)),
                    None => health(a.health).into(),
                },
                a.version.clone(),
                usage(&a.memory),
                usage(&a.disk),
                a.url.clone().unwrap_or("-".into()),
            ]
        }));
        out.push('\n');
        out.push_str(&table(&rows, "", |i| {
            i.checked_sub(1)
                .map_or("", |i| health_colour(s.apps[i].health))
        }));
        let pages = s.apps.iter().map(|a| (&a.name, &a.page_problem));
        page_problems(&mut out, pages);
        for app in &s.apps {
            at_home(&mut out, app);
        }
    }
    shared_folders(&mut out, &s.folders);
    if s.problems.is_empty() {
        // Said, so that nobody has to go through every app's logs to be sure.
        out.push_str("\nNo problems.\n");
    } else {
        out.push_str("\nProblems\n");
        for p in &s.problems {
            let app = p.app.as_ref().map_or(String::new(), |a| format!("{a}: "));
            let _ = writeln!(out, "  {app}{} ({})", clean(&p.text), ago(p.since));
        }
    }
    if !s.runs.is_empty() {
        out.push_str("\nTrine woke an agent\n");
        for run in s.runs.iter().take(3) {
            let state = run.outcome.as_deref().unwrap_or("It is at work now.");
            let _ = writeln!(
                out,
                "  {}: {} {}",
                ago(run.started),
                clean(&run.why),
                clean(state)
            );
            if !run.changes.is_empty() {
                let ids: Vec<_> = run.changes.iter().map(u64::to_string).collect();
                let _ = writeln!(out, "    Its changes: {}", ids.join(", "));
            }
            if let Some(words) = &run.words {
                let _ = writeln!(out, "    The agent's words, not Trine's: {}", clean(words));
            }
        }
    }
    if !s.waiting.is_empty() {
        out.push_str("\nWaiting for the owner\n");
        out.push_str(&changes(&s.waiting));
    }
    out
}
fn page_problems<'a>(
    out: &mut String,
    apps: impl Iterator<Item = (&'a String, &'a Option<String>)>,
) {
    for (name, problem) in apps {
        if let Some(problem) = problem {
            let _ = writeln!(out, "\n{name}: {}", clean(problem));
        }
    }
}
fn at_home(out: &mut String, app: &api::App) {
    if let Some(at) = &app.at_home {
        let _ = writeln!(out, "Devices at home use {} {at}.", app.name);
    }
}
fn address(out: &mut String, at: &AddressState) {
    let who = match &at.served {
        Some(served) if served.ready => "at home",
        Some(_) => "at home, once it is ready",
        None if at.proxy => "through the owner's own web proxy",
        None => {
            "on this server itself, and with `trine connect`. `trine address` gives it one at home"
        }
    };
    let _ = writeln!(out, "Address {}, {who}", at.url);
}
fn backup(out: &mut String, state: Option<&BackupState>) {
    let Some(b) = state else {
        out.push_str("Nothing is backed up elsewhere. `trine drives` shows where backups could go, and `trine backup-to` has them go there.\n");
        return;
    };
    let _ = writeln!(
        out,
        "Backup to {}: last good {}, next {}",
        clean(&b.called),
        b.last_good.map_or("never".into(), ago),
        b.next.map_or("not set".into(), |at| match at - now() {
            s if s <= 0 => "due".into(),
            s if s < 3600 => format!("in {}m", s / 60),
            s => format!("in {}h", s / 3600),
        }),
    );
    if let Some(why) = &b.failed {
        let _ = writeln!(out, "The last backup didn't work. {}", clean(why));
    }
    for (app, why) in &b.skipped {
        let _ = writeln!(out, "Not in the last backup: {app}. {}", clean(why));
    }
    if !b.password_saved {
        out.push_str("The owner hasn't kept the backup password elsewhere yet. Without it a new server can't restore. The owner can save it privately under “Keep your backup password” on the dashboard home page.\n");
    }
}
pub fn app(d: &AppDetail) -> String {
    let a = &d.app;
    let mut out = format!(
        "{} is {}. Version {}. Revision {}. {}\nMemory {}, disk {}\n",
        a.name,
        paint(health_colour(a.health), health(a.health).into()),
        a.version,
        a.revision,
        a.url.as_deref().unwrap_or("It has no web page."),
        usage(&a.memory),
        usage(&a.disk),
    );
    if let Some(problem) = &a.page_problem {
        let _ = writeln!(out, "{}", clean(problem));
    }
    at_home(&mut out, a);
    if let Some(id) = a.change {
        let _ = writeln!(out, "Change {id} is being made to it now.");
    }
    if !d.services.is_empty() {
        out.push_str("\nServices\n");
        let rows: Vec<_> = d
            .services
            .iter()
            .map(|s| {
                let mut row = vec![
                    s.name.clone(),
                    match (s.running, s.ready) {
                        (true, true) => "ready",
                        (true, false) => "running, not ready",
                        _ => "not running",
                    }
                    .into(),
                ];
                if s.restarts > 0 {
                    row.push(format!("restarted {}×", s.restarts));
                }
                if let Some(code) = s.exit {
                    row.push(exit(code));
                }
                row
            })
            .collect();
        out.push_str(&table(&rows, "  ", |_| ""));
    }
    if !d.secrets.is_empty() {
        let list: Vec<_> = d
            .secrets
            .iter()
            .map(|(name, set)| {
                if *set {
                    name.clone()
                } else {
                    format!("{name} (no value yet)")
                }
            })
            .collect();
        let _ = writeln!(out, "\nSecrets: {}", list.join(", "));
    }
    if !d.copies.is_empty() {
        out.push_str("\nSaved copies\n");
        let rows: Vec<_> = d
            .copies
            .iter()
            .map(|c| {
                vec![
                    c.id.clone(),
                    ago(c.at),
                    format!("version {}", c.version),
                    match (c.kept, c.change) {
                        (Kept::Backup, _) => "in the backup".into(),
                        (Kept::Here, Some(id)) => format!("before change {id}"),
                        (Kept::Here, None) => "here".into(),
                    },
                ]
            })
            .collect();
        out.push_str(&table(&rows, "  ", |_| ""));
    }
    let _ = write!(out, "\nIts file\n{}", d.file);
    out
}
fn exit(code: i32) -> String {
    match code {
        137 => "last exit 137 (killed, often out of memory)".into(),
        139 => "last exit 139 (crashed)".into(),
        _ => format!("last exit {code}"),
    }
}
/// One day per heading and repeated lines once, because a model pays for each word.
pub fn logs(lines: &[LogLine]) -> String {
    let mut out = String::new();
    let mut day = String::new();
    let mut i = 0;
    while i < lines.len() {
        let line = &lines[i];
        let same = lines[i..]
            .iter()
            .take_while(|l| l.text == line.text && l.service == line.service)
            .count();
        let (date, time) = date_time(line.at);
        if date != day {
            let _ = writeln!(out, "{date} UTC");
            day = date;
        }
        let service = line
            .service
            .as_ref()
            .map_or(String::new(), |s| format!("{s}: "));
        let times = if same > 1 {
            format!(" (×{same})")
        } else {
            String::new()
        };
        let _ = writeln!(out, "{time} {service}{}{times}", short(&line.text, 500));
        i += same;
    }
    if lines.is_empty() {
        out.push_str("It wrote nothing.\n");
    }
    out
}
pub fn catalog(apps: &[CatalogEntry]) -> String {
    let rows: Vec<_> = apps
        .iter()
        .map(|a| {
            vec![
                a.manifest.name.clone(),
                if a.installed { "installed" } else { "" }.into(),
                a.manifest.about.clone(),
            ]
        })
        .collect();
    if rows.is_empty() {
        return "The catalog is empty.\n".into();
    }
    let mut out = table(&rows, "", |_| "32");
    let pages = apps.iter().map(|a| (&a.manifest.name, &a.page_problem));
    page_problems(&mut out, pages);
    out
}
pub fn changes(changes: &[Change]) -> String {
    if changes.is_empty() {
        return "No changes.\n".into();
    }
    let rows: Vec<_> = changes
        .iter()
        .map(|c| {
            vec![
                c.id.to_string(),
                state(c.state).into(),
                ago(c.created),
                actor(&c.by),
                format!("{}: {}", clean(&c.title), clean(&c.reason)),
            ]
        })
        .collect();
    table(&rows, "  ", |i| state_colour(changes[i].state))
}
fn list(out: &mut String, title: &str, items: impl IntoIterator<Item = String>) {
    let mut items = items.into_iter().peekable();
    if items.peek().is_some() {
        let _ = writeln!(out, "{title}");
        for item in items {
            let _ = writeln!(out, "  {}", clean(&item));
        }
    }
}
pub fn preview(p: &Preview) -> String {
    let mut out = String::new();
    list(&mut out, "It would", p.effects.iter().cloned());
    approval(&mut out, p);
    if p.needs_approval.is_empty() && p.asks.is_empty() {
        out.push_str("It needs no approval.\n");
    }
    if !p.undoable {
        out.push_str("It can't be undone.\n");
    }
    warning(&mut out, p);
    out
}
fn warning(out: &mut String, p: &Preview) {
    if let Some(warning) = &p.warning {
        let _ = writeln!(out, "{} {}", paint("33", "Warning:".into()), clean(warning));
    }
}
fn approval(out: &mut String, p: &Preview) {
    if let Some(review) = &p.review {
        let _ = writeln!(
            out,
            "Review {:?} · {}",
            review.risk_tier,
            clean(&review.reasons.join(" "))
        );
        if let Some(grant) = &review.delegated_by {
            let _ = writeln!(out, "Authorized by {}", clean(grant));
        }
    }
    list(
        out,
        "The owner (\"you\" below) has to approve, because",
        p.needs_approval.iter().cloned(),
    );
    list(
        out,
        "The owner has to type in",
        p.asks
            .iter()
            .map(|(name, about)| format!("{name}: {about}")),
    );
}
pub fn step(created: i64, step: &Step) -> String {
    format!("  +{}s {}", (step.at - created).max(0), clean(&step.text))
}
pub fn change(c: &Change) -> String {
    let mut out = format!(
        "Change {} is {}: {}\nBy {}, {}. Why: {}\n",
        c.id,
        paint(state_colour(c.state), state(c.state).into()),
        clean(&c.title),
        actor(&c.by),
        ago(c.created),
        clean(&c.reason),
    );
    list(&mut out, "Effects", c.preview.effects.iter().cloned());
    approval(&mut out, &c.preview);
    if matches!(c.state, State::Waiting) {
        warning(&mut out, &c.preview);
    }
    if !c.steps.is_empty() {
        out.push_str("Steps\n");
        for s in &c.steps {
            let _ = writeln!(out, "{}", step(c.created, s));
        }
    }
    if let Some(id) = c.undone_by {
        let _ = writeln!(out, "Change {id} undid it.");
    }
    if c.can_undo {
        let _ = writeln!(
            out,
            "It can be undone. Preview first with trine undo {} --preview.",
            c.id
        );
    }
    out
}
/// What only the owner gets to see, and only once.
pub fn told(told: &Told, terminal: bool) -> String {
    let mut out = String::new();
    if !told.qr.is_empty() {
        out.push_str(&picture(&told.qr, terminal));
    }
    if told.steps.is_empty() {
        let _ = writeln!(out, "\n{}", told.text);
    }
    for step in &told.steps {
        let _ = writeln!(out, "\n{}\n\n  {}", step.about, step.copy);
    }
    out
}
/// For a camera, from rows of `1` for dark and `0` for light. Two rows are one line of text, so
/// that it fits in a window of 80 columns. A camera needs dark on light, whatever the window looks like,
/// so a `terminal` is told both colours, by numbers that no theme changes. Elsewhere it is drawn for
/// light text on a dark page.
pub fn picture(rows: &[String], terminal: bool) -> String {
    let mut out = String::from("\n");
    for two in rows.chunks(2) {
        let drawn = |row: usize, x: usize| {
            let dark = two.get(row).and_then(|r| r.as_bytes().get(x)) == Some(&b'1');
            dark == terminal
        };
        let line = (0..two[0].len()).map(|x| match (drawn(0, x), drawn(1, x)) {
            (true, true) => '█',
            (true, false) => '▀',
            (false, true) => '▄',
            (false, false) => ' ',
        });
        if terminal {
            out.push_str("\x1b[38;5;16;48;5;231m");
        }
        out.extend(line);
        out.push_str(if terminal { "\x1b[0m\n" } else { "\n" });
    }
    out
}
fn drives(drives: &[Drive]) -> String {
    let mut out = String::new();
    for drive in drives {
        let free = drive.free_mib;
        let free = free.map_or_else(String::new, |mib| format!(", {} free", size(mib)));
        let _ = writeln!(
            out,
            "{}, {}{free}",
            clean(&drive.name),
            size(drive.size_mib)
        );
        let about = match (&drive.backup_to, &drive.problem) {
            (Some(to), _) => format!("Backups can go there as {to}"),
            (None, Some(problem)) => clean(problem),
            (None, None) => {
                "This server runs from it, so a backup there would be lost together with the rest."
                    .into()
            }
        };
        let _ = writeln!(out, "  {about}");
    }
    if !drives.iter().any(|drive| drive.backup_to.is_some()) {
        out.push_str("No drive here can take backups yet. Plug one in and look again.\n");
    }
    out
}

fn places(places: &[Place]) -> String {
    if places.is_empty() {
        return "No agent is let in yet.\n".into();
    }
    let row = |place: &Place| {
        let kind = match (place.kind, &place.person) {
            (PlaceKind::User, _) => "a user of this server".into(),
            (PlaceKind::Device, _) => "a paired computer, for its agents".into(),
            (PlaceKind::Cloud, _) => "cloud sessions".into(),
            (PlaceKind::Chat, _) => "chats in the owner's app".into(),
            (PlaceKind::Phone, None) => "a device of the owner".into(),
            (PlaceKind::Phone, Some(person)) => format!("a device of {person}, for their apps"),
        };
        vec![
            place.name.clone(),
            kind,
            format!("added {}", ago(place.added)),
            place
                .last_seen
                .map_or("never seen".into(), |at| format!("seen {}", ago(at))),
        ]
    };
    let rows: Vec<_> = places.iter().map(row).collect();
    table(&rows, "", |_| "")
}

fn people(people: &[Person], there: bool, opens: &BTreeMap<String, Vec<Role>>) -> String {
    let mut out = match (people, there) {
        (_, false) => {
            return "Nobody has a sign-in for the apps yet. The first app that needs one brings Pocket ID along, which keeps them.\n".into();
        }
        ([], true) => "Nobody has a sign-in for the apps yet. The owner makes theirs first: trine invite NAME\n".into(),
        (people, true) => {
            let row = |person: &Person| {
                let ready = if person.ready { "" } else { "has no passkey yet" };
                vec![
                    person.name.clone(),
                    clean(&person.title),
                    person.role.word().into(),
                    ready.into(),
                ]
            };
            let rows: Vec<_> = people.iter().map(row).collect();
            table(&rows, "", |_| "")
        }
    };
    if !opens.is_empty() {
        let row = |(app, who): (&String, &Vec<Role>)| {
            let who: Vec<_> = who.iter().map(|role| role.group()).collect();
            vec![app.clone(), format!("opens for {}", who.join(", "))]
        };
        let rows: Vec<_> = opens.iter().map(row).collect();
        out += "\n";
        out += &table(&rows, "", |_| "");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn app_text_cannot_steer_the_terminal() {
        assert_eq!(clean("\x1b[31mred\x1b[0m\r\x07 ok\tx"), "red ok x");
        assert_eq!(clean("\x1b]0;title\x07"), "]0;title");
        assert_eq!(short("abcdef", 4), "abcd… (2 more)");
    }
    #[test]
    fn dates_are_right_across_leap_days() {
        assert_eq!(date_time(0), ("1970-01-01".into(), "00:00:00".into()));
        assert_eq!(date_time(951_782_400).0, "2000-02-29");
        assert_eq!(
            date_time(1_798_761_599),
            ("2026-12-31".into(), "23:59:59".into())
        );
    }
    #[test]
    fn drives_say_how_to_use_them_or_why_not() {
        let drive = Drive {
            name: "Seagate Expansion".into(),
            size_mib: 1_907_729,
            ..Drive::default()
        };
        let good = Drive {
            free_mib: Some(512),
            backup_to: Some("drive:1A2B-3C4D".into()),
            ..drive.clone()
        };
        let text = reply(&Reply::Drives { drives: vec![good] }).unwrap();
        assert_eq!(
            text,
            "Seagate Expansion, 1.8T, 512M free\n  Backups can go there as drive:1A2B-3C4D\n"
        );
        let locked = Drive {
            problem: Some("It can only be read.".into()),
            ..drive.clone()
        };
        let own = Drive {
            same_disk: true,
            ..drive
        };
        let text = reply(&Reply::Drives {
            drives: vec![locked, own],
        })
        .unwrap();
        assert!(text.contains("  It can only be read.\n"), "{text}");
        assert!(text.contains("  This server runs from it"), "{text}");
        assert!(text.ends_with("Plug one in and look again.\n"), "{text}");
    }
    #[test]
    fn status_says_what_to_do_without_a_backup_or_an_address() {
        let report = Status {
            host: "box".into(),
            simulated: true,
            version: "0".into(),
            you: Actor::OWNER,
            memory: Usage {
                used_mib: 1,
                total_mib: 2,
            },
            disk: Usage {
                used_mib: 1,
                total_mib: 2,
            },
            address: AddressState {
                url: "http://localhost:7474".into(),
                proxy: false,
                served: None,
            },
            backup: None,
            folders: vec![],
            apps: vec![],
            problems: vec![],
            runs: vec![],
            waiting: vec![],
        };
        let text = status(&report);
        assert!(
            text.contains("`trine backup-to` has them go there."),
            "{text}"
        );
        assert!(
            text.contains("Address http://localhost:7474, on this server itself"),
            "{text}"
        );
    }
    #[test]
    fn a_picture_is_dark_on_light_in_any_terminal() {
        let rows = ["00000", "01100", "01010", "00110", "00000"].map(String::from);
        let read = |line: &str, dark: bool| {
            let top = |c| matches!(c, '█' | '▀') == dark;
            let bottom = |c| matches!(c, '█' | '▄') == dark;
            let row = |is: &dyn Fn(char) -> bool| -> String {
                line.chars()
                    .map(|c| if is(c) { '1' } else { '0' })
                    .collect()
            };
            [row(&top), row(&bottom)]
        };
        let text = picture(&rows, true);
        let lines: Vec<_> = text
            .trim()
            .lines()
            .flat_map(|line| {
                let line = line.strip_prefix("\x1b[38;5;16;48;5;231m").unwrap();
                read(line.strip_suffix("\x1b[0m").unwrap(), true)
            })
            .collect();
        assert_eq!(lines[..5], rows);
        assert_eq!(lines[5], "00000");
        let text = picture(&rows, false);
        assert!(!text.contains('\x1b'));
        let lines: Vec<_> = text[1..].lines().flat_map(|l| read(l, false)).collect();
        assert_eq!(lines[..5], rows);
    }
    #[test]
    fn repeated_log_lines_are_told_once() {
        let line = |at, text: &str| LogLine {
            at,
            service: Some("db".into()),
            text: text.into(),
        };
        assert_eq!(
            logs(&[line(1, "a"), line(2, "a"), line(86400, "b")]),
            "1970-01-01 UTC\n00:00:01 db: a (×2)\n1970-01-02 UTC\n00:00:00 db: b\n"
        );
    }
}
