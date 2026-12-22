//! Who a service runs as, by the names its image knows.
use std::io;

#[derive(Debug, PartialEq, Clone)]
pub struct User {
    pub uid: u32,
    pub gid: u32,
    pub groups: Vec<u32>,
    pub home: String,
}
fn fields(file: &str) -> impl Iterator<Item = Vec<&str>> {
    file.lines().map(|line| line.trim().split(':').collect())
}
/// `wanted` is a name or number, optionally with `:group`. Numbers need not be in the files.
pub fn find(wanted: &str, passwd: &str, group: &str) -> io::Result<User> {
    let (name, group_name) = match wanted.split_once(':') {
        Some((name, group)) => (name, Some(group).filter(|g| !g.is_empty())),
        None => (wanted, None),
    };
    let name = if name.is_empty() { "0" } else { name };
    let unknown =
        |what: &str, name: &str| io::Error::other(format!("the image has no {what} \"{name}\""));

    let entry = fields(passwd)
        .filter(|f| f.len() >= 6)
        .find(|f| f[0] == name || f[2] == name);
    let known = entry.and_then(|f| Some((f[0], f[2].parse().ok()?, f[3].parse().ok()?, f[5])));
    let (login, uid, gid, home) = match known {
        Some(found) => found,
        None => ("", name.parse().map_err(|_| unknown("user", name))?, 0, "/"),
    };
    let mut user = User {
        uid,
        gid,
        groups: vec![],
        home: if home.is_empty() { "/" } else { home }.into(),
    };
    match group_name {
        Some(name) => {
            user.gid = fields(group)
                .find(|f| f.len() >= 3 && f[0] == name)
                .map_or(name, |f| f[2])
                .parse()
                .map_err(|_| unknown("group", name))?;
        }
        None if !login.is_empty() => {
            user.groups = fields(group)
                .filter(|f| f.len() >= 4 && f[3].split(',').any(|member| member == login))
                .filter_map(|f| f[2].parse().ok())
                .collect();
        }
        None => {}
    }
    Ok(user)
}

#[cfg(test)]
mod tests {
    use super::*;
    const PASSWD: &str = "root:x:0:0:root:/root:/bin/sh\npostgres:x:999:998::/var/lib/postgresql:/bin/bash\nbroken\n";
    const GROUP: &str = "root:x:0:\npostgres:x:998:\nssl:x:101:other,postgres\n";

    #[test]
    fn as_an_image_spells_it() {
        let find = |wanted| find(wanted, PASSWD, GROUP).unwrap();
        let postgres = User {
            uid: 999,
            gid: 998,
            groups: vec![101],
            home: "/var/lib/postgresql".into(),
        };
        assert_eq!(find("postgres"), postgres);
        assert_eq!(find("999"), postgres);
        assert_eq!((find("").uid, find("").home), (0, "/root".into()));
        let mixed = find("postgres:ssl");
        assert_eq!((mixed.uid, mixed.gid, mixed.groups), (999, 101, vec![]));
        let numbers = find("65532:65533");
        assert_eq!(
            (numbers.uid, numbers.gid, numbers.home),
            (65532, 65533, "/".into())
        );
        assert_eq!(find("1000").gid, 0);
    }
    #[test]
    fn unknown_names_are_errors() {
        assert!(
            find("nobody", PASSWD, GROUP)
                .unwrap_err()
                .to_string()
                .contains("nobody")
        );
        assert!(find("root:nogroup", PASSWD, GROUP).is_err());
    }
}
