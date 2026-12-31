//! The app files Trine ships keep to the rules in `apps/README.md`.
use std::{fs, path::PathBuf};
use trine_core::manifest::{Image, Manifest, NeedsHttps};

/// Each file with its name, without `.toml`.
fn apps() -> Vec<(String, String)> {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps");
    let mut apps: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "toml"))
        .map(|path| {
            let name = path.file_stem().unwrap().to_str().unwrap().to_string();
            (name, fs::read_to_string(path).unwrap())
        })
        .collect();
    apps.sort();
    assert!(!apps.is_empty());
    apps
}
fn parsed() -> Vec<(String, String, Manifest)> {
    let read = |(name, text): (String, String)| {
        let app = Manifest::parse(&text).unwrap_or_else(|e| panic!("{name}: {e}"));
        (name, text, app)
    };
    apps().into_iter().map(read).collect()
}

#[test]
fn every_file_parses_and_is_named_after_its_app() {
    for (name, _, app) in parsed() {
        assert_eq!(app.name, name);
        assert!(app.website.is_some(), "{name} has no website");
        assert!(app.first_use.is_some(), "{name} has no first_use");
    }
}
#[test]
fn every_image_has_an_exact_version() {
    for (name, _, app) in parsed() {
        for service in app.services.values() {
            let tag = Image::parse(&service.image).unwrap().tag;
            // At least major.minor, so `latest`, `17` and `stable` are all out.
            let mut parts = tag.trim_start_matches('v').split('.');
            let major = parts.next().unwrap_or_default();
            let minor = parts.next().unwrap_or_default();
            let exact = !major.is_empty()
                && major.bytes().all(|b| b.is_ascii_digit())
                && minor.starts_with(|c: char| c.is_ascii_digit());
            // Immich's PostgreSQL is tagged by PostgreSQL major and extension version.
            let extension = tag.contains("-vectorchord");
            assert!(exact || extension, "{name}: {}", service.image);
        }
    }
}
#[test]
fn every_web_page_names_its_health_path() {
    for (name, text, app) in parsed() {
        assert!(app.web.is_some(), "{name} has no web page");
        assert!(
            text.lines().any(|line| line.starts_with("health = ")),
            "{name} doesn't say its health path"
        );
    }
}
/// Seen in a browser, see `apps/README.md`. A page that needs https says it to the owner first.
#[test]
fn a_page_that_refuses_http_says_so_in_first_use() {
    let mut needing = vec![];
    for (name, _, app) in parsed() {
        let Some(needs) = app.web.unwrap().needs_https else {
            continue;
        };
        let first_use = app.first_use.unwrap();
        assert!(
            needs != NeedsHttps::Always || first_use.contains("https://"),
            "{name}: {first_use}"
        );
        needing.push((name, needs));
    }
    assert_eq!(
        needing,
        [
            ("actual".into(), NeedsHttps::ExceptLocalhost),
            ("opencode".into(), NeedsHttps::ExceptLocalhost),
            ("pocket-id".into(), NeedsHttps::ExceptLocalhost),
            ("vaultwarden".into(), NeedsHttps::Always),
        ]
    );
}
#[test]
fn every_file_says_why_it_reaches_what_it_does() {
    for (name, text, app) in parsed() {
        let lines: Vec<&str> = text.lines().collect();
        let explained = if app.network == Default::default() {
            lines.iter().any(|line| line.starts_with("# No network."))
        } else {
            lines
                .windows(2)
                .any(|two| two[0].starts_with('#') && two[1].starts_with("[network"))
        };
        assert!(explained, "{name} needs a comment on its network");
    }
}
#[test]
fn a_service_that_others_wait_for_says_when_it_is_ready() {
    for (name, _, app) in parsed() {
        for service in app.services.values() {
            for other in &service.after {
                assert!(
                    app.services[other].ready.is_some(),
                    "{name}: {other} has no `ready`"
                );
            }
        }
    }
}
#[test]
fn every_app_has_a_check_that_runs_it() {
    let checks = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps/checks");
    for (name, _, _) in parsed() {
        assert!(checks.join(format!("{name}.sh")).is_file(), "{name}");
    }
}
