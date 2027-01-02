//! Mistakes in an app file that are allowed, but seldom meant.
use trine_core::manifest::{Image, Manifest, words};

pub fn on(app: &Manifest) -> Vec<String> {
    let mut advice = vec![];
    let mut say = |text: String| advice.push(text);
    for (name, service) in &app.services {
        if let Some(image) = Image::parse(&service.image)
            && image.digest.is_none()
            && !image.tag.bytes().any(|b| b.is_ascii_digit())
        {
            say(format!(
                "Service `{name}`: the tag \"{}\" moves. Name an exact version, so that an update is a change of its own.",
                image.tag
            ));
        }
        for (key, value) in &service.env {
            let upper = key.to_ascii_uppercase();
            let named = ["PASSWORD", "PASSWD", "SECRET", "TOKEN", "_KEY"]
                .iter()
                .any(|w| upper.ends_with(w));
            // `scheme://user:password@host`
            let in_address = value
                .split_once("://")
                .and_then(|(_, rest)| rest.split_once('@'))
                .is_some_and(|(user, _)| user.contains(':'));
            let secret = (named && !value.starts_with('/')) || in_address;
            if secret && !value.is_empty() && !words(value).any(|w| w.starts_with("secret.")) {
                say(format!(
                    "Service `{name}`: `{key}` looks like a secret in plain sight. Declare it under [secrets] and write {{{{secret.name}}}}."
                ));
            }
        }
        if service.command.iter().any(|c| c.contains("{{")) {
            say(format!(
                "Service `{name}`: `command` isn't filled in. Use {{{{…}}}} in `env` or `files`."
            ));
        }
        for other in &service.after {
            if app.services[other].ready.is_none() {
                say(format!(
                    "Service `{other}` has no `ready` port, so `{name}` starts before it answers."
                ));
            }
        }
    }
    if app.services.values().all(|s| s.data.is_empty()) {
        say("No service has `data`, so nothing the app saves is kept after a restart.".into());
    }
    for name in app.secrets.keys() {
        let word = format!("secret.{name}");
        let used = app.services.values().any(|s| {
            s.env
                .values()
                .chain(s.files.values())
                .any(|text| words(text).any(|w| w == word))
        });
        if !used {
            say(format!("Secret `{name}` is never used."));
        }
    }
    advice
}

#[cfg(test)]
mod tests {
    use super::*;
    const APP: &str = r#"
name = "notes"
title = "Notes"
about = "Keeps notes."
memory = "256M"
disk = "1G"
[secrets]
database = { generate = 32 }
[services.app]
image = "docker.io/a/notes:1.2"
after = ["db"]
env = { DB_PASSWORD = "{{secret.database}}" }
[services.db]
image = "docker.io/library/postgres:17"
data = ["/var/lib/postgresql/data"]
ready = 5432
env = { POSTGRES_PASSWORD = "{{ secret.database }}" }
"#;
    #[test]
    fn a_good_file_gets_no_advice() {
        assert_eq!(on(&Manifest::parse(APP).unwrap()), [""; 0]);
    }
    #[test]
    fn likely_mistakes_are_named() {
        for (from, to, says) in [
            ("notes:1.2", "notes:latest", "moves"),
            ("{{secret.database}}", "hunter2", "plain sight"),
            (
                "DB_PASSWORD = \"{{secret.database}}\"",
                "DB = \"postgres://a:b@db/a\"",
                "plain sight",
            ),
            ("ready = 5432", "", "no `ready` port"),
            ("data = [\"/var/lib/postgresql/data\"]", "", "nothing"),
            (
                "[services.app]",
                "other = { generate = 20 }\n[services.app]",
                "`other` is never used",
            ),
        ] {
            assert!(APP.contains(from));
            let advice = on(&Manifest::parse(&APP.replacen(from, to, 1)).unwrap());
            assert!(
                advice.len() == 1 && advice[0].contains(says),
                "{to}: {advice:?}"
            );
        }
    }
    #[test]
    fn the_example_that_the_skill_teaches_is_a_good_file() {
        let page = include_str!("../../../plugin/skills/trine/references/app-files.md");
        let file = page.split("```toml\n").nth(1).unwrap();
        let file = file.split("```").next().unwrap();
        // It shows a secret that the owner types, which this app has no use for.
        assert_eq!(
            on(&Manifest::parse(file).unwrap()),
            ["Secret `mail` is never used."]
        );
    }
}
