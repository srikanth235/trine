//! Exercise the final engine review over the same request path used by agents.
use super::{Home, NOTES, apply, error, new_dir, online, propose, quick, swap};
use crate::{auth, engine::Engine, simulated::Simulated, store::Store};
use std::{fs, path::PathBuf, sync::Arc};
use trine_core::{
    api::{Action, Code, Reply, Request, Review, RiskTier, State},
    config::Config,
    manifest::Image,
    paths::Paths,
};

fn tier(home: &Home, action: Action) -> RiskTier {
    let preview = match home.agent(Request::Preview { action }) {
        Reply::Preview(preview) => preview,
        other => panic!("expected a preview: {other:?}"),
    };
    let review = preview.review.unwrap();
    assert!(!review.reasons.is_empty());
    assert_eq!(review.private, review.risk_tier == RiskTier::T3);
    let typed = review.risk_tier == RiskTier::T2;
    assert_eq!(review.confirm_text.is_some(), typed);
    review.risk_tier
}

#[test]
fn review_the_actual_runtime_diff_including_unchanged_mutable_tags() {
    use RiskTier::*;
    let home = Home::new();
    assert_eq!(tier(&home, apply(NOTES)), T3);
    home.owner_does(apply(NOTES));
    assert_eq!(tier(&home, apply(NOTES)), T3);
    for (from, to, expected) in [
        ("Keeps notes.", "Keeps lists.", T0),
        ("1G", "2G", T1),
        ("256M", "512M", T2),
        ("8080", "8081", T3),
        (":1.0", ":1.1", T3),
        ("KEY =", "AUTH_KEY =", T3),
        ("generate = 32", "generate = 36", T3),
    ] {
        let action = apply(&swap(NOTES, from, to));
        assert_eq!(tier(&home, action), expected, "{from}");
    }
    assert_eq!(tier(&home, online("example.org")), T3);
    let edit = home.agent_does(apply(&swap(NOTES, "Keeps notes.", "Keeps lists.")));
    assert_eq!(edit.state, State::Done);
    assert!(edit.can_undo);
    let undo = home.agent_does(Action::Undo { id: edit.id });
    assert_eq!(undo.state, State::Done);
}

fn isolated(name: &str) -> String {
    format!(
        r#"name = "{name}"
title = "Reader"
about = "Local reader."
memory = "256M"
disk = "1G"
[services.app]
image = "docker.io/example/reader:1.0"
"#
    )
}

#[test]
fn a_combined_edit_cannot_hide_a_larger_impact_behind_an_internal_link() {
    let home = Home::new();
    let base = isolated("source");
    home.owner_does(apply(&base));
    let link = format!("{base}\n[network.provides]\nfeed = 8080\n");
    assert_eq!(tier(&home, apply(&link)), RiskTier::T1);
    let mixed = swap(&link, "256M", "512M");
    assert_eq!(tier(&home, apply(&mixed)), RiskTier::T2);
    let sensitive = swap(&link, "feed =", "oidc =");
    assert_eq!(tier(&home, apply(&sensitive)), RiskTier::T3);
}

#[test]
fn a_plan_resolves_the_new_provider_then_journals_each_step() {
    let home = Home::new();
    let provider = format!(
        "{}\n[network.provides]\noidc = 8080\n",
        isolated("identity")
    );
    let client = format!("{}\n[network]\nuses = [\"oidc\"]\n", isolated("reader"));
    let actions = vec![apply(&provider), apply(&client)];
    let waiting = home.agent_does(Action::Plan { actions });
    assert_eq!(waiting.state, State::Waiting);
    assert_eq!(waiting.preview.review.unwrap().risk_tier, RiskTier::T3);
    assert!(waiting.children.is_empty());
    let done = home.approve(waiting.id, &[]);
    assert_eq!(done.state, State::Done, "{done:?}");
    assert_eq!(done.children.len(), 2);
    for (id, app) in done.children.iter().zip(["identity", "reader"]) {
        let step = home.change(*id);
        assert_eq!(step.state, State::Done);
        assert_eq!(step.app.as_deref(), Some(app));
        assert!(step.preview.review.unwrap().delegated_by.is_some());
    }
    let reader = home.engine.present("reader").unwrap();
    assert_eq!(reader.links["oidc"].born, done.children[0]);
    let undo = home.follow(home.agent(Request::PlanRollback {
        id: done.id,
        why: "Retire both services.".into(),
    }));
    assert_eq!(undo.state, State::Waiting);
    let Action::Plan { actions } = undo.action else {
        panic!("expected a plan");
    };
    let id = done.children[1];
    assert_eq!(actions[0], Action::Undo { id });
}

#[test]
fn plans_reject_duplicate_targets_and_private_input_before_execution() {
    let home = Home::new();
    let duplicate = Action::Plan {
        actions: vec![apply(NOTES), apply(NOTES)],
    };
    assert_eq!(error(home.agent(propose(duplicate))).0, Code::Invalid);
    let secret = swap(NOTES, "generate = 32", "about = \"Owner password\"");
    let private = Action::Plan {
        actions: vec![apply(&secret)],
    };
    assert_eq!(error(home.agent(propose(private))).0, Code::OwnerOnly);
}

fn catalog_home(dir: PathBuf, apps: PathBuf) -> Home {
    let mut paths = Paths::inside(&dir);
    paths.apps = apps;
    let host = Arc::new(Simulated::with_pace(&paths, 0.0));
    let engine = Engine::new(
        Store::open(&paths).unwrap(),
        &paths,
        &Config::default(),
        host,
        Arc::<super::wake::Fake>::default(),
        true,
        quick(),
    )
    .unwrap();
    let owner = auth::new_session(&engine.store).unwrap();
    let agent = auth::new_token().unwrap();
    engine
        .store
        .put_agent("helper", &auth::hash(&agent))
        .unwrap();
    engine.wake().unwrap();
    Home {
        dir,
        engine,
        owner,
        agent,
        config: Config::default(),
    }
}

fn shipped_apps() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps")
}

fn shipped(name: &str) -> String {
    fs::read_to_string(shipped_apps().join(format!("{name}.toml"))).unwrap()
}

fn review(home: &Home, action: Action) -> Review {
    let Reply::Preview(preview) = home.agent(Request::Preview { action }) else {
        panic!("expected a preview");
    };
    let review = preview.review.unwrap();
    assert!(!review.reasons.is_empty());
    assert_eq!(review.private, review.risk_tier == RiskTier::T3);
    review
}

fn without_digests(file: &str) -> String {
    file.lines()
        .map(|line| {
            let Some(rest) = line.strip_prefix("image = \"") else {
                return line.to_string();
            };
            let image = rest.trim_end_matches('"');
            match image.split_once("@sha256:") {
                Some((tagged, _)) => format!("image = \"{tagged}\""),
                None => line.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

fn with_digest(file: &str, digest: &str) -> String {
    file.lines()
        .map(|line| {
            let Some(rest) = line.strip_prefix("image = \"") else {
                return line.to_string();
            };
            let image = rest.trim_end_matches('"');
            let tagged = image
                .split_once("@sha256:")
                .map_or(image, |(tagged, _)| tagged);
            format!("image = \"{tagged}@sha256:{digest}\"")
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

#[test]
fn shipped_isolated_catalog_installs_are_routine() {
    let home = catalog_home(new_dir(), shipped_apps());
    for name in ["vaultwarden", "forgejo", "actual", "paperless"] {
        let file = shipped(name);
        for service in trine_core::manifest::Manifest::parse(&file)
            .unwrap()
            .services
            .values()
        {
            assert!(
                Image::parse(&service.image).is_some_and(|image| image.digest.is_some()),
                "{name}"
            );
        }
        let reviewed = review(&home, apply(&file));
        assert_eq!(reviewed.risk_tier, RiskTier::T1, "{name}");
        assert!(!reviewed.private, "{name}");
        assert!(reviewed.confirm_text.is_none(), "{name}");
    }
}

#[test]
fn what_a_file_says_about_https_changes_neither_the_review_nor_the_running_app() {
    let home = catalog_home(new_dir(), shipped_apps());
    let file = shipped("vaultwarden");
    let older = file.replace("needs_https = \"always\"\n", "");
    assert_ne!(older, file);
    home.owner_does(apply(&older));
    let boots = || {
        let logs = home.engine.host.logs("vaultwarden", 1000).unwrap();
        logs.iter()
            .filter(|l| l.text.starts_with("Booting"))
            .count()
    };
    let before = boots();
    assert!(before > 0);
    assert_eq!(home.app("vaultwarden").app.page_problem, None);
    assert_eq!(tier(&home, apply(&file)), RiskTier::T0);

    let done = home.agent_does(apply(&file));
    assert_eq!(done.state, State::Done, "{done:#?}");
    assert_eq!(boots(), before);
    let problem = home.app("vaultwarden").app.page_problem.unwrap();
    assert!(problem.contains("needs an https:// address"), "{problem}");
    let Reply::Catalog { apps } = home.agent(Request::Catalog { name: None }) else {
        panic!("no catalog");
    };
    let said: Vec<_> = apps
        .iter()
        .filter(|entry| entry.page_problem.is_some())
        .map(|entry| entry.manifest.name.as_str())
        .collect();
    assert_eq!(said, ["opencloud", "vaultwarden"]);
}

#[test]
fn catalog_trust_keeps_untrusted_and_exposed_installs_private() {
    let home = catalog_home(new_dir(), shipped_apps());
    let vaultwarden = shipped("vaultwarden");
    assert_eq!(tier(&home, apply(NOTES)), RiskTier::T3);
    assert_eq!(
        tier(&home, apply(&without_digests(&vaultwarden))),
        RiskTier::T3
    );
    assert_eq!(
        tier(
            &home,
            apply(&vaultwarden.replace(
                "docker.io/vaultwarden/server",
                "docker.io/example/vaultwarden"
            ))
        ),
        RiskTier::T3
    );
    assert_eq!(
        tier(&home, apply(&with_digest(&vaultwarden, &"a".repeat(64)))),
        RiskTier::T3
    );
    // Less room for it is still the same software. A folder or a device isn't the app's alone.
    let small = vaultwarden.replace("disk = \"2G\"", "disk = \"1G\"");
    assert_ne!(small, vaultwarden);
    assert_eq!(tier(&home, apply(&small)), RiskTier::T1);
    let device = format!("{vaultwarden}\n[home]\nreach = [\"192.168.1.20:8123\"]\n");
    assert_eq!(tier(&home, apply(&device)), RiskTier::T3);
    let outbound = format!("{vaultwarden}\n[network]\noutbound = [\"https\"]\n");
    let reviewed = review(&home, apply(&outbound));
    assert_eq!(reviewed.risk_tier, RiskTier::T3);
    assert!(reviewed.private);
    for name in ["miniflux", "mealie", "immich", "uptime-kuma"] {
        let reviewed = review(&home, apply(&shipped(name)));
        assert_eq!(reviewed.risk_tier, RiskTier::T3, "{name}");
        assert!(reviewed.private, "{name}");
    }
    home.owner_does(apply(&vaultwarden));
    let access = review(
        &home,
        Action::WebAccess {
            app: "vaultwarden".into(),
            mode: "closed".into(),
            until: None,
        },
    );
    assert_eq!(access.risk_tier, RiskTier::T3);
    assert!(access.private);
}

#[test]
fn an_agent_supplied_digest_cannot_inherit_trust_from_a_catalog_tag() {
    let dir = new_dir();
    let apps = dir.join("catalog");
    let home = catalog_home(dir, apps.clone());
    fs::create_dir_all(&apps).unwrap();
    let tagged = without_digests(&shipped("pocket-id"));
    fs::write(apps.join("pocket-id.toml"), &tagged).unwrap();
    let pinned = with_digest(&tagged, &"b".repeat(64));
    assert_eq!(tier(&home, apply(&tagged)), RiskTier::T3);
    assert_eq!(tier(&home, apply(&pinned)), RiskTier::T3);

    fs::write(apps.join("pocket-id.toml"), &pinned).unwrap();
    assert_eq!(tier(&home, apply(&pinned)), RiskTier::T1);
    home.owner_does(apply(&pinned));
    fs::write(apps.join("pocket-id.toml"), &tagged).unwrap();
    let changed = with_digest(&tagged, &"c".repeat(64));
    assert_eq!(tier(&home, apply(&changed)), RiskTier::T3);
}

#[test]
fn shipped_catalog_files_carry_multiarch_digests() {
    let apps = shipped_apps();
    for entry in fs::read_dir(&apps).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|ext| ext != "toml") {
            continue;
        }
        let manifest =
            trine_core::manifest::Manifest::parse(&fs::read_to_string(&path).unwrap()).unwrap();
        for service in manifest.services.values() {
            let image = Image::parse(&service.image).expect(&service.image);
            let digest = image.digest.expect(&service.image);
            assert_eq!(digest.len(), 71, "{}", path.display());
            assert!(digest.starts_with("sha256:"), "{}", path.display());
        }
    }
}
