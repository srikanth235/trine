//! The owner opts into this protocol for one fixed REST repository. Never
//! probe an agent-supplied URL, follow a redirect or return a server body.
use crate::storage::MIB;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{io::Read, net::IpAddr, time::Duration};
use trine_core::host::{Repository, Result};
use ureq::{
    Agent,
    http::Uri,
    tls::{RootCerts, TlsConfig},
};

const BAD: &str = "The backup vault did not confirm a valid hard quota. Check its address, credentials and connection.";
const WORK: u64 = 4;

#[derive(Deserialize)]
pub struct Quota {
    version: u8,
    limit_bytes: u64,
    maximum_bytes: u64,
    used_bytes: u64,
    available_bytes: u64,
}

impl Quota {
    pub fn limit_mib(&self) -> u64 {
        self.limit_bytes / MIB
    }
    fn check(&self) -> Result {
        if self.version != 1
            || self.limit_bytes == 0
            || self.maximum_bytes < self.limit_bytes
            || !self.limit_bytes.is_multiple_of(MIB)
            || !self.maximum_bytes.is_multiple_of(MIB)
            || self.available_bytes > self.limit_bytes.saturating_sub(self.used_bytes)
        {
            return Err(BAD.into());
        }
        Ok(())
    }
    pub fn validate(&self, expected: u64, next: u64) -> Result {
        self.check()?;
        if expected != self.limit_mib() {
            return Err("The vault quota changed. Check readiness and preview again.".into());
        }
        if next == expected
            || next > self.maximum_bytes / MIB
            || next < self.used_bytes.div_ceil(MIB) + WORK + 1
        {
            return Err("Choose a different whole MiB limit within the vault maximum and leave at least 5 MiB above the current usage.".into());
        }
        Ok(())
    }
    pub fn allowance(&self, app: bool) -> Result<u64> {
        let free = self.available_bytes / MIB;
        let space = free.saturating_sub(WORK);
        if space == 0 {
            return Err("The remote backup vault is full. Keep previous snapshots and review its hard quota in readiness.".into());
        }
        Ok(if app {
            space - (space / 4).min(256)
        } else {
            space
        })
    }
    pub fn report(&self) -> Value {
        let allowance = self.allowance(true);
        json!({
            "kind":"vault", "enforced":true, "ready":allowance.is_ok(),
            "limit_mib":self.limit_mib(), "maximum_mib":self.maximum_bytes/MIB,
            "used_mib":self.used_bytes.div_ceil(MIB), "repository_free_mib":self.available_bytes/MIB,
            "repository_reserve_mib":WORK, "app_write_limit_mib":allowance.as_ref().ok(), "reason":allowance.err()
        })
    }
}

fn endpoint(to: &str) -> Result<String> {
    let base = to.strip_prefix("rest:").ok_or(BAD)?;
    let uri: Uri = base.parse().map_err(|_| BAD)?;
    let host = uri.host().ok_or(BAD)?;
    let loopback = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<IpAddr>()
        .is_ok_and(|i| i.is_loopback());
    if uri.authority().is_none_or(|a| a.as_str().contains('@'))
        || uri.query().is_some()
        || base.contains(['#', '\\'])
        || !base.ends_with('/')
        || !(uri.scheme_str() == Some("https") || (loopback && uri.scheme_str() == Some("http")))
    {
        return Err("Use a vault REST address ending in / over HTTPS or a loopback IP tunnel. Keep the password out of it.".into());
    }
    Ok(format!("{base}trine-quota"))
}

/// Whether a vault can be at this address.
pub fn validate_address(to: &str) -> Result {
    endpoint(to).map(drop)
}
pub fn validate_repository(repo: &Repository) -> Result {
    endpoint(&repo.to)?;
    if repo.env.get("RESTIC_REST_USERNAME").map(String::as_str) != Some("trine")
        || repo.env.get("RESTIC_REST_PASSWORD").is_none_or(|p| {
            !(32..=256).contains(&p.len()) || !p.bytes().all(|c| c.is_ascii_graphic())
        })
    {
        return Err("The vault needs its own password, of at least 32 characters. Give the place again and type it.".into());
    }
    Ok(())
}

pub fn enabled(repo: &Repository) -> bool {
    repo.env.get("TRINE_VAULT").is_some_and(|v| v == "1")
}

pub fn inspect(repo: &Repository) -> Result<Quota> {
    request(repo, None)
}

pub fn resize(repo: &Repository, expected: u64, next: u64) -> Result {
    inspect(repo)?.validate(expected, next)?;
    let result = request(repo, Some((expected, next)))?;
    if result.limit_mib() != next || inspect(repo)?.limit_mib() != next {
        return Err("Vault resize not confirmed. Recheck readiness before retrying.".into());
    }
    Ok(())
}

fn request(repo: &Repository, change: Option<(u64, u64)>) -> Result<Quota> {
    if !enabled(repo) {
        return Err("The owner must configure a Trine backup vault first.".into());
    }
    validate_repository(repo)?;
    let url = endpoint(&repo.to)?;
    let auth = data_encoding::BASE64
        .encode(format!("trine:{}", repo.env["RESTIC_REST_PASSWORD"]).as_bytes());
    let agent: Agent = Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .tls_config(
            TlsConfig::builder()
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .timeout_global(Some(Duration::from_secs(4)))
        .http_status_as_error(false)
        .build()
        .into();
    let header = format!("Basic {auth}");
    let mut reply = match change {
        Some((expected, next)) => agent
            .put(&url)
            .header("Authorization", header)
            .header("Content-Type", "application/json")
            .send(
                json!({"expected_bytes":expected*MIB, "limit_bytes":next*MIB})
                    .to_string()
                    .as_bytes(),
            ),
        None => agent.get(&url).header("Authorization", header).call(),
    }
    .map_err(|_| BAD)?;
    match reply.status().as_u16() {
        200 => (),
        409 => {
            return Err(
                "The vault is busy or its quota changed. Check readiness and preview again.".into(),
            );
        }
        507 => return Err("The requested quota is outside the vault's available capacity.".into()),
        _ => return Err(BAD.into()),
    }
    let mut bytes = Vec::new();
    reply
        .body_mut()
        .as_reader()
        .take(4097)
        .read_to_end(&mut bytes)
        .map_err(|_| BAD)?;
    if bytes.len() > 4096 {
        return Err(BAD.into());
    }
    let value: Quota = serde_json::from_slice(&bytes).map_err(|_| BAD)?;
    value.check()?;
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn credentials_only_go_to_a_fixed_secure_destination() {
        for url in [
            "rest:http://example.org/",
            "rest:https://a:secret@example.org/",
            "rest:https://example.org/?to=wrong/",
            "rest:https://example.org/folder",
            "sftp:example.com",
        ] {
            assert!(endpoint(url).is_err());
        }
        assert!(endpoint("rest:http://127.0.0.1:4811/").is_ok());
        assert!(endpoint("rest:https://example.org/rest/").is_ok());
    }
    #[test]
    fn limits_are_finite_consistent_and_checked_against_current_usage() {
        let mut q = Quota {
            version: 1,
            limit_bytes: 64 * MIB,
            maximum_bytes: 128 * MIB,
            used_bytes: 32 * MIB,
            available_bytes: 32 * MIB,
        };
        assert_eq!(q.allowance(true).unwrap(), 21);
        q.validate(64, 96).unwrap();
        assert!(q.validate(32, 96).is_err());
        assert!(q.validate(64, 129).is_err());
        assert!(q.validate(64, 36).is_err());
        q.validate(64, 37).unwrap();
        q.available_bytes = 0;
        q.check().unwrap();
        assert!(q.allowance(false).is_err());
        q.available_bytes = u64::MAX;
        assert!(q.check().is_err());
    }
}
