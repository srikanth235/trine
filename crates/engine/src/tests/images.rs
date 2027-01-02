//! Whether an app's images fit is said before anyone is asked, as far as registries tell.
use super::*;
use crate::simulated::ImageStore;
use trine_host::Space;

const IMAGE: &str = "docker.io/example/notes:1.0";

/// A store of 2.5 GiB for images, as on a small server.
fn small(sizes: &[(&str, u64)]) -> (Home, Simulated) {
    let dir = new_dir();
    let host = Simulated::with_pace(&Paths::inside(&dir), 0.0);
    *host.image_store() = Some(ImageStore {
        space: Space {
            left: 2000,
            limit: 2560,
            taken: 0,
            most: 20_000,
            containers: true,
        },
        sizes: sizes
            .iter()
            .map(|(name, mib)| ((*name).into(), *mib))
            .collect(),
        asked: vec![],
    });
    (Home::with(dir, Arc::new(host.clone())), host)
}
fn asked(host: &Simulated) -> usize {
    host.image_store().as_ref().unwrap().asked.len()
}
fn preview(home: &Home, action: Action) -> Reply {
    home.agent(Request::Preview { action })
}
fn warning(home: &Home, action: Action) -> Option<String> {
    match preview(home, action) {
        Reply::Preview(preview) => preview.warning,
        other => panic!("{other:?}"),
    }
}

#[test]
fn images_that_cant_fit_are_refused_before_anyone_is_asked() {
    let (home, host) = small(&[(IMAGE, 1500)]);
    let (code, why) = error(preview(&home, apply(NOTES)));
    assert_eq!(code, Code::Invalid);
    for told in ["`notes`", "at least 6064 MiB", "2000 MiB are left"] {
        assert!(why.contains(told), "{why}");
    }
    // The numbers are the ones that the command takes.
    let way = "`trine storage-quota images 2560 ";
    let next = why
        .split_once(way)
        .expect(&why)
        .1
        .split_once('`')
        .unwrap()
        .0;
    let next: u64 = next.parse().unwrap();
    assert!(next > 2560 + 4064 && next.is_multiple_of(128), "{why}");
    assert_eq!(error(home.agent(propose(apply(NOTES)))).1, why);
    assert!(
        home.engine
            .store
            .changes(None, None, 10)
            .unwrap()
            .is_empty()
    );
    // With that it fits.
    let grown = |space: &mut Space| {
        space.left += (next - space.limit) * 63 / 64;
        space.limit = next;
    };
    grown(&mut host.image_store().as_mut().unwrap().space);
    assert_eq!(warning(&home, apply(NOTES)), None);
    // A server without room for that is told so instead.
    host.image_store().as_mut().unwrap().space = Space {
        left: 2000,
        limit: 2560,
        taken: 0,
        most: 3000,
        containers: true,
    };
    let (_, why) = error(preview(&home, apply(NOTES)));
    assert!(why.contains("disk has no room"), "{why}");
    assert!(!why.contains("storage-quota"), "{why}");
}
#[test]
fn images_that_fit_or_that_nobody_knows_arent_mentioned() {
    let (home, _) = small(&[(IMAGE, 100)]);
    assert_eq!(warning(&home, apply(NOTES)), None);
    assert_eq!(home.owner_does(apply(NOTES)).state, State::Done);
    // The registry doesn't answer, or it isn't one that Trine asks.
    let (home, host) = small(&[]);
    assert_eq!(warning(&home, apply(NOTES)), None);
    assert_eq!(asked(&host), 1);
    assert_eq!(home.owner_does(apply(NOTES)).state, State::Done);
}
#[test]
fn images_that_may_not_fit_come_with_a_warning_and_can_still_be_tried() {
    let (home, host) = small(&[(IMAGE, 300), ("docker.io/example/other:1.0", 1)]);
    let said = warning(&home, apply(NOTES)).expect("a warning");
    for told in [
        "may not fit",
        "about 2464 MiB",
        "`trine storage-quota images 2560 3072`",
    ] {
        assert!(said.contains(told), "{said}");
    }
    // Free space changes until the owner decides. That is no reason to ask them again.
    let waiting = change(home.agent(propose(apply(NOTES))));
    assert_eq!(waiting.state, State::Waiting);
    assert_eq!(waiting.preview.warning, Some(said));
    host.image_store().as_mut().unwrap().space.left -= 10;
    assert_eq!(home.approve(waiting.id, &[]).state, State::Done);

    let other = swap(
        &swap(NOTES, "name = \"notes\"", "name = \"other\""),
        IMAGE,
        "docker.io/example/other:1.0",
    );
    let bigger = swap(NOTES, "notes:1.0", "notes:2.0");
    let size = ("docker.io/example/notes:2.0".into(), 250);
    host.image_store().as_mut().unwrap().sizes.extend([size]);
    let actions = vec![apply(&other), apply(&bigger)];
    let plan = home.agent_does(Action::Plan { actions });
    let said = plan.preview.warning.as_ref().expect("a warning");
    assert!(said.contains("`other` and `notes`"), "{said}");
    host.image_store().as_mut().unwrap().space.left -= 10;
    let done = home.approve(plan.id, &[]);
    assert_eq!(done.state, State::Done, "{done:#?}");
}
#[test]
fn registries_are_asked_only_for_someone_who_may_change_something() {
    let (home, host) = small(&[(IMAGE, 100)]);
    let action = apply(NOTES);
    let stranger = home.ask("nobody", Request::Preview { action });
    assert_eq!(error(stranger).0, Code::SignIn);
    assert_eq!(asked(&host), 0);
    home.owner(propose(Action::AgentGuard {
        mode: "frozen".into(),
    }));
    error(preview(&home, apply(NOTES)));
    assert_eq!(asked(&host), 0);
    // An approval goes by what is known. It doesn't wait for anyone.
    home.owner(propose(Action::AgentGuard {
        mode: "normal".into(),
    }));
    let waiting = change(home.agent(propose(apply(NOTES))));
    let before = asked(&host);
    assert_eq!(home.approve(waiting.id, &[]).state, State::Done);
    assert_eq!(asked(&host), before);
}
