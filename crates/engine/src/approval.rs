//! Approval is derived from resolved effects. The transport only selects how to show it.
use crate::{
    auth, catalog,
    engine::{Engine, internal, lock, place},
    now,
    people::signs_in,
    policy::{Plan, Target},
    record::App,
    sharing,
};
use std::collections::BTreeMap;
use trine_core::{
    api::{Action, Actor, Failure, Health, Review, RiskTier, RiskTier::*},
    config::Approve,
    home::is_shared,
    manifest::{Image, Manifest, PEOPLE},
};

pub(crate) const TTL: i64 = 1800;

/// Whether the owner typed the phrase that the review asks for. A phone starts it with a capital
/// letter and adds a space, and people copy the quotes. App names have no capitals, so none of that
/// can mean another change.
pub(crate) fn confirms(phrase: Option<&str>, typed: Option<&str>) -> bool {
    let plain = |text: &str| {
        let quote = |c: char| c.is_whitespace() || "\"'`\u{201c}\u{201d}".contains(c);
        text.trim_matches(quote).to_lowercase()
    };
    phrase.map(plain) == typed.map(plain)
}

fn pinned(m: &Manifest) -> bool {
    m.services
        .values()
        .all(|s| Image::parse(&s.image).is_some_and(|i| i.digest.is_some()))
}

/// How much room an app gets, and which folders and devices are in its file, is up to the owner.
fn is_same_software(listed: &Manifest, wanted: &Manifest) -> bool {
    let listed = Manifest {
        memory: wanted.memory,
        cpus: wanted.cpus,
        disk: wanted.disk,
        folders: wanted.folders.clone(),
        home: wanted.home.clone(),
        ..listed.clone()
    };
    listed == *wanted
}
fn sensitive(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [
        "oidc", "auth", "sso", "database", "admin", "postgres", "mysql", "redis", "ldap", "vault",
        "smtp", "db",
    ]
    .iter()
    .any(|word| name.contains(word))
}

fn application(
    old: Option<&App>,
    target: &App,
    apps: &BTreeMap<String, App>,
    trusted: bool,
) -> (RiskTier, &'static str) {
    let m = &target.manifest;
    let n = &m.network;
    let Some(app) = old else {
        if !trusted || !pinned(m) {
            return (
                T3,
                "New software that Trine's own list doesn't have like this.",
            );
        }
        // What everyone signs in with is part of Trine, though it runs as an app.
        let offers = n.provides.keys().any(|name| name != PEOPLE);
        if !n.outbound.is_empty() || !n.uses.is_empty() || offers {
            return (T3, "New software that reaches the internet or other apps.");
        }
        if sharing::is_connected(m) {
            return (
                T3,
                "New software can reach shared folders or devices at home.",
            );
        }
        return (
            T1,
            "Install an app from Trine's own list. It reaches nothing else.",
        );
    };
    let old = &app.manifest;
    if app.removed || app.born == 0 {
        return (T3, "Bring back an app with its old data.");
    }
    if old.secrets != m.secrets || app.secrets != target.secrets {
        return (T3, "Change which passwords or keys the app gets.");
    }
    let prior = &old.network;
    if n.outbound.iter().any(|host| !prior.outbound.contains(host)) {
        return (T3, "Let the app reach something new on the internet.");
    }
    if old.home != m.home {
        return (T3, "Change what the app has to do with devices at home.");
    }
    if sharing::without_sizes(old) != sharing::without_sizes(m) {
        return (T3, "Change which shared folders the app can open, or how.");
    }
    if old.sign_in != m.sign_in {
        return (T3, "Change who can open the app.");
    }
    if old.web.as_ref().map(|w| w.port) != m.web.as_ref().map(|w| w.port) {
        return (T3, "Change where the app's page is, or whether it has one.");
    }
    if old.services != m.services || !app.same_images(target) {
        let mut compare = m.clone();
        for (name, service) in &mut compare.services {
            let Some(before) = old.services.get(name) else {
                return (T3, "Add another program to the app.");
            };
            if service.data != before.data {
                return (T3, "Change which folders survive a restart.");
            }
            service.image.clone_from(&before.image);
        }
        if compare.services != old.services {
            return (T3, "Change how the app's programs run.");
        }
        if !trusted || !pinned(m) || n != prior || app.links != target.links {
            return (
                T3,
                "Run a version that Trine's own list doesn't have, or change what it reaches.",
            );
        }
        return (
            T2,
            "Run another version from Trine's own list. It may change how its data is kept.",
        );
    }
    if prior != n || app.links != target.links {
        let peers = target.links.iter().chain(&app.links);
        if app.unseen
            || !m.secrets.is_empty()
            || !prior.outbound.is_empty()
            || n.provides
                .keys()
                .chain(prior.provides.keys())
                .any(|s| sensitive(s))
            || peers.into_iter().any(|(s, link)| {
                sensitive(s)
                    || apps.get(&link.app).is_none_or(|p| {
                        p.unseen
                            || p.removed
                            || p.born != link.born
                            || !p.manifest.secrets.is_empty()
                            || !p.manifest.network.outbound.is_empty()
                            || !p.links.is_empty()
                    })
            })
            || apps
                .values()
                .any(|other| other.links.values().any(|l| l.born == app.born))
        {
            return (
                T3,
                "Change a connection that is private, or that other apps need.",
            );
        }
    }
    if m.memory != old.memory || m.cpus != old.cpus {
        return (
            T2,
            "Change how much memory or processor the app gets. It restarts.",
        );
    }
    if prior != n || app.links != target.links {
        return (T1, "Change which other apps it talks to.");
    }
    if m.disk != old.disk {
        return (T1, "Grow this app's data disk. Trine cannot shrink it.");
    }
    if m.folders != old.folders {
        return (T1, "Grow a shared folder. Trine cannot shrink it.");
    }
    // The port was compared above. `needs_https` only informs, in Trine's own words.
    let health = |m: &Manifest| m.web.as_ref().map(|w| w.health.clone());
    if health(old) != health(m) || old.first_use != m.first_use || old.website != m.website {
        return (
            T1,
            "Change how Trine checks the app, or what its first steps say.",
        );
    }
    (T0, "Only the app's display text changes.")
}

impl Engine {
    /// What the owner still does before Trine makes a serious change that they asked for themselves.
    pub(crate) fn own_check(
        &self,
        by: &Actor,
        tier: RiskTier,
    ) -> Result<Option<&'static str>, Failure> {
        Ok(match by {
            Actor::Owner { .. } if tier < T3 => None,
            Actor::Owner { phone: Some(_) } => {
                Some("Confirm with your fingerprint, face or screen lock.")
            }
            Actor::Owner { phone: None } if self.factor_enabled()? => {
                Some("Confirm with your owner authenticator.")
            }
            _ => None,
        })
    }
    pub(crate) fn classify(
        &self,
        plan: &mut Plan,
        by: &Actor,
        apps: &BTreeMap<String, App>,
    ) -> Result<(), Failure> {
        let old = apps.get(&plan.app);
        let dependent = old.is_some_and(|app| {
            let everyone = plan.app == PEOPLE;
            apps.values().any(|a| {
                !a.removed && a.links.values().any(|l| l.born == app.born)
                    || everyone && signs_in(a)
            })
        });
        let mut delegated = None;
        let agent = matches!(by, Actor::Agent { .. });
        let (mut tier, why) = match &plan.action {
            Action::Apply { .. } => {
                let Target::App(target) = &plan.target else {
                    return Err(internal("Missing app target.".into()));
                };
                let needs_trust = old.is_none_or(|o| {
                    o.manifest.services != target.manifest.services || !o.same_images(target)
                });
                // Pulls use the digest instead of the tag. Only the catalog can vouch
                // for that digest, even if a proposal keeps the same tag.
                let trusted = needs_trust
                    && catalog::read(&self.paths.apps)
                        .iter()
                        .any(|(listed, _)| is_same_software(listed, &target.manifest));
                application(old, target, apps, trusted)
            }
            Action::Restart { .. }
            | Action::Start { .. }
            | Action::Stop { .. }
            | Action::Remove { .. }
                if dependent =>
            {
                (T3, "Other apps need this one.")
            }
            Action::Restart { app }
                if lock(&self.seen)
                    .get(app)
                    .is_some_and(|s| matches!(s.health, Health::Down | Health::Unwell))
                    && self.recent(app)? < 3 =>
            {
                (T0, "Restart an app that isn't well.")
            }
            Action::Restart { .. } => (T1, "The app is away for a moment."),
            Action::Start { .. } => (T1, "Start the app as it was."),
            Action::Stop { .. } => (T1, "Nobody can use the app until it is started again."),
            Action::Remove { .. } => (T2, "Remove the app and keep its data."),
            Action::Backup => (T1, "Each app stops for a moment."),
            Action::RestoreDrill { .. } => (T1, "Fetch a copy to look at. The app stays as it is."),
            Action::Alerts { mode, .. } if mode == "test" => {
                (T1, "Send a test message to the receiver you set.")
            }
            Action::RecoveryTarget { hours, .. } if *hours > 0 => {
                (T2, "Change when Trine warns about an old backup.")
            }
            Action::Erase { .. } => (T3, "Delete data for good."),
            Action::Restore { app, .. } if is_shared(app).is_some() => (
                T1,
                "Bring deleted files back into a folder that apps share.",
            ),
            Action::Restore { .. }
            | Action::RestoreBox { .. }
            | Action::RestoreIsolated { .. }
            | Action::Undo { .. } => (T3, "Put older data in place of what is there now."),
            Action::ShowSecret { .. }
            | Action::SetSecret { .. }
            | Action::ShowBackupPassword
            | Action::ExportKit
            | Action::KeptBackupPassword => (T3, "Show, change or keep something secret."),
            Action::Pair { .. }
            | Action::ShutOut { .. }
            | Action::Invite { .. }
            | Action::SetRole { .. }
            | Action::RemovePerson { .. }
            | Action::Delegate { .. }
            | Action::AgentGuard { .. }
            | Action::Emergency { .. } => (T3, "Change access to the server."),
            Action::Address { .. } => (T3, "Change how this server is reached."),
            Action::BackupTo { .. } => (T3, "Change where the data of every app goes."),
            Action::WebAccess { .. }
            | Action::WebPolicy { .. }
            | Action::Firewall { .. }
            | Action::BlockIp { .. }
            | Action::Quarantine { .. }
            | Action::TrafficWatch { .. }
            | Action::RateLimit { .. }
            | Action::Reconnect { .. } => {
                (T3, "Change who reaches an app, or how it is protected.")
            }
            Action::Schedule { .. }
            | Action::Recurring { .. }
            | Action::Objective { .. }
            | Action::RecoveryTarget { .. }
            | Action::ConfirmCheck { .. }
            | Action::Alerts { .. }
            | Action::StorageQuota { .. }
            | Action::ImagePolicy { .. }
            | Action::LockBackups { .. } => (
                T3,
                "Change a rule, or what may happen later without asking.",
            ),
            Action::Plan { .. } => return Err(internal("Expected a combined plan review.".into())),
        };
        let mut reasons = vec![why.to_owned()];
        let mode = self.agent_mode()?;
        let policy = self.image_policy()?;
        if plan.data.is_some() {
            tier = T3;
            reasons.push("What was saved since then goes.".into());
        }
        if !plan.preview.asks.is_empty()
            || plan.action.tells()
            || (agent && mode == "review")
            || plan
                .preview
                .needs_approval
                .iter()
                .any(|n| n == crate::protection::REVIEW_IMAGE)
        {
            tier = T3;
        }
        if !plan.preview.needs_approval.is_empty() && tier == T0 {
            tier = T3;
        }
        if agent
            && mode == "normal"
            && tier <= T1
            && !dependent
            && plan.preview.needs_approval.is_empty()
            && matches!(
                plan.action,
                Action::Restart { .. } | Action::Start { .. } | Action::Stop { .. }
            )
            && let Some(name) = place(by)
            && let Some(Action::Delegate {
                mode,
                expires: Some(until),
                ..
            }) = self.grant(name)?
            && until > now()
            && matches!(mode.as_str(), "restart" | "operate")
        {
            delegated = Some(format!("{mode} grant for {name} until {until}"));
        }
        if tier == T3
            && matches!(plan.action, Action::Apply { .. })
            && let Target::App(app) = &mut plan.target
        {
            app.unseen = false;
        }
        let private = tier == T3 || self.config().approve == Approve::Dashboard;
        if agent && tier != T0 && delegated.is_none() && plan.preview.needs_approval.is_empty() {
            plan.preview.needs_approval.extend(reasons.clone());
        }
        let confirm_text = (tier == T2).then(|| match &plan.action {
            Action::Remove { app } => format!("remove {app}"),
            Action::RecoveryTarget { app, hours } => format!("alert {app} {hours}h"),
            _ => format!("change {}", plan.app),
        });
        let mut versions = BTreeMap::new();
        for (name, app) in apps {
            if name == &plan.app
                || plan.app.is_empty()
                || app.links.values().any(|l| l.app == plan.app)
                || matches!(&plan.target, Target::App(t) if t.links.values().any(|l| &l.app == name))
            {
                versions.insert(name, (app.born, app.last));
            }
        }
        let requires_totp = tier == T3 && self.factor_enabled()?;
        // A chat that the owner connects from a device of theirs gets what an agent may, and they can
        // disconnect it. So opening Trine there with their finger is enough.
        let chat = by.phone().is_some() && matches!(plan.action, Action::Pair { name: None, .. });
        if !chat && let Some(check) = self.own_check(by, tier)? {
            if let Action::SetSecret { secret, .. } = &plan.action {
                plan.preview
                    .asks
                    .entry(secret.clone())
                    .or_insert_with(|| "New value".into());
            }
            plan.preview.needs_approval.push(check.into());
        }
        let digest = auth::hash(
            &serde_json::to_string(&(
                by,
                &plan.action,
                plan.undoes,
                &plan.preview,
                &versions,
                tier,
                private,
                requires_totp,
                &mode,
                &policy,
                &delegated,
            ))
            .map_err(|e| internal(e.to_string()))?,
        );
        plan.preview.review = Some(Review {
            risk_tier: tier,
            reasons,
            digest,
            confirm_text,
            private,
            requires_totp,
            delegated_by: delegated,
        });
        Ok(())
    }
}
