use std::{
    collections::{BTreeMap, BTreeSet},
    io,
};
pub type Vars = BTreeMap<String, String>;
pub const VAULT: &str = "/etc/trine/app-secrets.enc";
pub fn read() -> io::Result<serde_json::Value> {
    serde_json::from_slice(&crate::vault::Record::Settings.read(VAULT)?)
        .map_err(|_| io::Error::other("Unavailable app settings"))
}
pub(crate) fn name_ok(id: u8, k: &str) -> bool {
    if !(3..=6).contains(&id)
        || k.is_empty()
        || k.len() > 96
        || k.as_bytes()[0].is_ascii_digit()
        || !k.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
    {
        return false;
    }
    let upper = k.to_ascii_uppercase();
    if matches!(
        upper.as_str(),
        "HOME"
            | "PATH"
            | "SHELL"
            | "USER"
            | "TMPDIR"
            | "LANG"
            | "PWD"
            | "OPENCODE_PASSWORD"
            | "OPENCODE_SERVER_PASSWORD"
            | "OPENCODE_SERVER_USERNAME"
            | "OPENCODE_DISABLE_AUTOUPDATE"
            | "BASH_ENV"
            | "ENV"
            | "HTTP_PROXY"
            | "HTTPS_PROXY"
            | "ALL_PROXY"
            | "NO_PROXY"
            | "SSL_CERT_FILE"
            | "SSL_CERT_DIR"
            | "NODE_EXTRA_CA_CERTS"
            | "NODE_OPTIONS"
            | "LISTEN_ADDR"
            | "RUN_MIGRATIONS"
            | "FETCHER_ALLOW_PRIVATE_NETWORKS"
            | "BASE_URL"
            | "ADMIN_USERNAME"
            | "ADMIN_PASSWORD"
            | "CREATE_ADMIN"
            | "DISABLE_LOCAL_AUTH"
            | "OAUTH2_OIDC_DISCOVERY_ENDPOINT"
            | "SSH_AUTH_SOCK"
            | "RUSTC_WRAPPER"
            | "NODE_TLS_REJECT_UNAUTHORIZED"
    ) {
        return false;
    }
    if [
        "TRINE_",
        "LD_",
        "DYLD_",
        "BUN_",
        "BASH_FUNC_",
        "GIT_",
        "XDG_",
        "DATABASE_",
        "POSTGRES_",
        "PGHOST",
        "PGUSER",
        "PGPASS",
        "STALWART_RECOVERY_",
        "FORGEJO__MAILER",
        "GITEA__MAILER",
        "OPENCODE_CONFIG",
        "OPENCODE_DB",
        "OPENCODE_SERVER_",
    ]
    .iter()
    .any(|p| upper.starts_with(p))
    {
        return false;
    }
    true
}
pub fn valid(id: u8, set: &Vars, remove: &[String]) -> bool {
    (3..=6).contains(&id)
        && set.len() + remove.len() <= 48
        && remove.iter().collect::<BTreeSet<_>>().len() == remove.len()
        && remove
            .iter()
            .all(|k| name_ok(id, k) && !set.contains_key(k))
        && set
            .iter()
            .all(|(k, v)| name_ok(id, k) && v.len() <= 8192 && !v.contains('\0'))
        && set
            .iter()
            .map(|(k, v)| k.len() + v.len() + 2)
            .sum::<usize>()
            <= 32768
}
pub fn settings(v: &serde_json::Value, id: u8) -> io::Result<Vars> {
    crate::settings::resolve(v, id)
}
pub fn local(v: &serde_json::Value, id: u8) -> io::Result<Vars> {
    let obj = &v["runtime_env"][id.to_string()];
    if obj.is_null() {
        return Ok(Vars::new());
    }
    let vars: Vars =
        serde_json::from_value(obj.clone()).map_err(|_| io::Error::other("Invalid settings"))?;
    if !valid(id, &vars, &[]) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(vars)
}
pub fn encode(vars: &Vars) -> Vec<u8> {
    let mut packet = Vec::new();
    for (k, v) in vars {
        packet.extend(k.bytes());
        packet.push(b'=');
        packet.extend(v.bytes());
        packet.push(0);
    }
    packet
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reserved() {
        for k in [
            "PATH",
            "LD_PRELOAD",
            "OPENCODE_PASSWORD",
            "BASH_ENV",
            "opencode_config_content",
            "https_proxy",
            "TRINE_SETUP",
            "1invalid",
            "FOO=bad",
            "FETCHER_ALLOW_PRIVATE_NETWORKS",
            "DATABASE_URL",
            "GIT_SSH_COMMAND",
        ] {
            assert!(!valid(6, &Vars::from([(k.into(), "x".into())]), &[]));
        }
    }
    #[test]
    fn isolation() {
        let saved = serde_json::json!({"runtime_env":{"6":{"API_KEY":"line1\nline2=abc$"}}});
        assert!(settings(&saved, 5).unwrap().is_empty());
        let vars = settings(&saved, 6).unwrap();
        assert_eq!(&encode(&vars), b"API_KEY=line1\nline2=abc$\0");
        assert!(!valid(6, &vars, &["API_KEY".into()]));
        assert!(!valid(2, &vars, &[]));
        assert!(!valid(
            6,
            &Vars::from([("BIG".into(), "a".repeat(8193))]),
            &[]
        ));
        assert!(!valid(6, &Vars::from([("ZERO".into(), "\0".into())]), &[]));
    }
}
