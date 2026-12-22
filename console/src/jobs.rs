use serde::{Deserialize, Serialize};
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum Job {
    Install {
        name: String,
        backup: bool,
        autostart: bool,
    },
    Settings {
        revision: u64,
        edit: crate::settings::Edit,
    },
    Environment {
        id: u8,
        set: crate::environment::Vars,
        remove: Vec<String>,
    },
    Configure {
        id: u8,
        weight: u16,
        limit_mib: u32,
        backup: bool,
        autostart: bool,
        restart: bool,
    },
    Clone {
        id: u8,
        name: String,
        backup: bool,
        autostart: bool,
    },
    Archive {
        id: u8,
        archived: bool,
    },
    Update {
        id: u8,
        image: String,
    },
    Restore {
        id: u8,
        snapshot: String,
    },
    Undo {
        id: u8,
    },
    Connect {},
    Disconnect {},
    Rotate {},
    Probe {},
}
impl Job {
    pub fn validate(&self) -> bool {
        let hash = |s: &str| s.len() == 64 && s.as_bytes().iter().all(|b| b.is_ascii_hexdigit());
        match self {
            Self::Settings { edit, .. } => edit.check().is_ok(),
            Self::Install { name, .. } => {
                name.trim() == name
                    && (1..=36).contains(&name.chars().count())
                    && !name.chars().any(char::is_control)
            }
            Self::Environment { id, set, remove } => {
                (!set.is_empty() || !remove.is_empty())
                    && crate::environment::valid(*id, set, remove)
            }
            Self::Configure {
                id,
                weight,
                limit_mib,
                ..
            } => {
                super::valid(*id)
                    && matches!(*weight, 25 | 100 | 400)
                    && (160..=1536).contains(limit_mib)
            }
            Self::Clone { id, name, .. } => {
                super::valid(*id)
                    && name.trim() == name
                    && (1..=36).contains(&name.chars().count())
                    && !name.chars().any(char::is_control)
            }
            Self::Archive { id, .. } => super::valid(*id) && *id > 5,
            Self::Update { id, image } => super::valid(*id) && hash(image),
            Self::Restore { id, snapshot } => super::valid(*id) && hash(snapshot),
            Self::Undo { id } => super::valid(*id),
            _ => true,
        }
    }
}
#[test]
fn only_registered_operations() {
    for input in [
        r#"{"kind":"install","name":"ok","backup":true,"autostart":true,"worker":"/bin/sh"}"#,
        r#"{"kind":"undo","id":91}"#,
        r#"{"kind":"restore","id":1,"snapshot":"../key"}"#,
        r#"{"kind":"rotate","id":3}"#,
        r#"{"kind":"delete"}"#,
        r#"{"kind":"archive","id":5,"archived":true}"#,
        r#"{"kind":"clone","id":1,"name":" ","autostart":false,"backup":true}"#,
        r#"{"kind":"configure","id":2,"weight":999,"limit_mib":256,"autostart":true,"restart":true,"backup":true}"#,
    ] {
        assert!(!serde_json::from_str::<Job>(input).is_ok_and(|j| j.validate()));
    }
}
