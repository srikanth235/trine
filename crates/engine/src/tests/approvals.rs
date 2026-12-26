//! Exercise the final engine review over the same request path used by agents.
use super::{Home, NOTES, apply, error, online, propose, swap};
use trine_core::api::{Action, Code, Reply, Request, RiskTier, State};

fn tier(home: &Home, action: Action) -> RiskTier {
    let Reply::Preview(preview) = home.agent(Request::Preview { action }) else {
        panic!("expected a preview");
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
