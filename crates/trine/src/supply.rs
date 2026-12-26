//! Static inspection on the MCP client. Give the scanners neither Trine credentials
//! nor a local container socket, project config, shell or user-selected arguments.
use crate::{
    client::{Result, internal},
    tools::invalid,
};
use serde_json::{Map, Value, json};
use std::{
    env, fs,
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use trine_core::manifest::Image;

fn workflow(id: &str) -> bool {
    let Some(path) = id.strip_prefix("https://github.com/") else {
        return false;
    };
    let Some((file, reference)) = path.split_once('@') else {
        return false;
    };
    let parts: Vec<_> = file.split('/').collect();
    let simple = |s: &str| {
        !matches!(s, "" | "." | "..")
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
    };
    id.len() <= 512
        && parts.len() == 5
        && parts[2..4] == [".github", "workflows"]
        && (file.ends_with(".yml") || file.ends_with(".yaml"))
        && parts.into_iter().all(simple)
        && (reference.starts_with("refs/tags/") || reference.starts_with("refs/heads/"))
        && reference.split('/').all(simple)
}

fn run(binary: &str, args: &[&str]) -> Result<Vec<u8>> {
    let missing = || {
        internal(format!(
            "Install {binary} on the computer running Trine MCP. No result was verified."
        ))
    };
    let path = env::var_os("PATH").ok_or_else(missing)?;
    // Never select a scanner from the current project directory.
    let cwd = env::current_dir().ok();
    let executable = env::split_paths(&path)
        .filter(|p| p.is_absolute() && Some(p) != cwd.as_ref())
        .map(|p| p.join(binary))
        .find(|p| {
            p.is_file()
                && p.canonicalize()
                    .ok()
                    .is_some_and(|p| p.parent() != cwd.as_deref())
        })
        .ok_or_else(missing)?;
    let temp = tempfile::tempdir()
        .map_err(|_| internal("Cannot create private scanner workspace.".into()))?;
    let destination = temp.path().join("report");
    let output = fs::File::create_new(&destination)
        .map_err(|_| internal("Cannot create scanner report.".into()))?;
    let mut command = Command::new(executable);
    command
        .args(args)
        .current_dir(temp.path())
        .env_clear()
        .env("HOME", temp.path())
        .env("TMPDIR", temp.path())
        .stdin(Stdio::null())
        .stdout(output)
        .stderr(Stdio::null());
    for name in [
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "NO_PROXY",
        "no_proxy",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
    ] {
        if let Some(value) = env::var_os(name) {
            command.env(name, value);
        }
    }
    if binary == "trivy" {
        let cache = env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| {
                env::var_os("HOME")
                    .map(|p| PathBuf::from(p).join(".cache"))
                    .filter(|p| p.is_absolute())
            });
        if let Some(dir) = cache {
            command.env("TRIVY_CACHE_DIR", dir.join("trine/trivy"));
        }
    }
    let mut child = command.spawn().map_err(|_| missing())?;
    let until = Instant::now() + Duration::from_secs(47);
    const MAX: u64 = 32 << 20;
    loop {
        if Instant::now() >= until || !fs::metadata(&destination).is_ok_and(|m| m.len() <= MAX) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(internal(
                "Inspection timed out or exceeded 32 MiB. No result was verified.".into(),
            ));
        }
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(None) => std::thread::sleep(Duration::from_millis(60)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                let message = if binary == "cosign" {
                    "Cosign did not verify the expected publisher. Check signature availability, identity and network access."
                } else {
                    "Trivy could not inspect the image. Check the client version, database and public registry access. Treat the result as unknown."
                };
                return Err(internal(message.into()));
            }
        }
    }
    if !fs::metadata(&destination).is_ok_and(|m| m.len() <= MAX) {
        return Err(internal("Scanner report too large or unavailable.".into()));
    }
    fs::read(destination).map_err(|_| internal("Missing scanner output.".into()))
}

fn summary(document: &Value, advisories: bool, offset: usize) -> Result<Value> {
    if document["bomFormat"] != "CycloneDX" {
        return Err(internal("Missing CycloneDX report.".into()));
    }
    let packages = document["components"]
        .as_array()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| internal("No component inventory was obtained.".into()))?;
    let vulnerabilities = document
        .get("vulnerabilities")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let total = if advisories {
        vulnerabilities.len()
    } else {
        packages.len()
    };
    let mut data = json!({"format":"CycloneDX","spec_version":document["specVersion"],"components":packages.len(),
        "offset":offset,"next_offset":(offset.saturating_add(50)<total).then(||offset+50),
        "scope":"Static package evidence only. Absence of findings cannot establish safety. Review licensing, release notes and application permissions separately."});
    if advisories {
        data["vulnerability_count"] = json!(vulnerabilities.len());
        let mut entries: Vec<_> = vulnerabilities
            .iter()
            .map(|v| {
                let severity = v["ratings"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|r| r["severity"].as_str())
                    .min_by_key(|s| priority(s))
                    .unwrap_or("unknown");
                json!({"id":v["id"],"severity":severity,"component":v["affects"][0]["ref"]})
            })
            .collect();
        entries.sort_by_key(|v| priority(v["severity"].as_str().unwrap_or_default()));
        data["findings"] = json!(
            entries
                .into_iter()
                .skip(offset)
                .take(50)
                .collect::<Vec<_>>()
        );
    } else {
        data["inventory"] = json!(
            packages
                .iter()
                .skip(offset)
                .take(50)
                .map(|c| json!({
                    "name":c["name"],"version":c["version"],"purl":c["purl"],"ref":c["bom-ref"]
                }))
                .collect::<Vec<_>>()
        );
    }
    Ok(data)
}
fn priority(s: &str) -> u8 {
    match s {
        "critical" => 0,
        "high" => 1,
        "medium" => 2,
        "low" => 3,
        _ => 4,
    }
}

pub fn review(text: &str, arch: &str, given: &Map<String, Value>) -> Result<(Value, String)> {
    let scan = given
        .get("scan")
        .and_then(Value::as_str)
        .unwrap_or("inventory");
    let id = given.get("identity").and_then(Value::as_str);
    let offset = given
        .get("offset")
        .and_then(Value::as_u64)
        .unwrap_or_default()
        .min(1_000_000) as usize;
    if !matches!(scan, "inventory" | "advisories" | "signature")
        || (scan == "signature") != id.is_some()
        || id.is_some_and(|identity| !workflow(identity))
    {
        return Err(invalid("Use inventory or advisories, or signature with an independently established exact GitHub Actions workflow identity.".into()));
    }
    let image =
        Image::parse(text).ok_or_else(|| invalid("Use a fully qualified tagged image.".into()))?;
    let (digest, index) = trine_host::inspect_image(text, arch).map_err(invalid)?;
    let platform = format!("{}@{digest}", image.source());
    let root = format!("{}@{index}", image.source());
    let mut data = if let Some(identity) = id {
        let issuer = "https://token.actions.githubusercontent.com";
        let raw = run(
            "cosign",
            &[
                "verify",
                "--certificate-identity",
                identity,
                "--certificate-oidc-issuer",
                issuer,
                "--output",
                "json",
                &root,
            ],
        )?;
        let result: Value = serde_json::from_slice(&raw)
            .map_err(|_| internal("Cannot confirm Cosign output.".into()))?;
        if !result.as_array().is_some_and(|v| {
            v.iter()
                .any(|s| s["critical"]["image"]["docker-manifest-digest"] == index)
        }) {
            return Err(internal(
                "No verified signature matched the resolved artifact.".into(),
            ));
        }
        json!({"signature_verified":true,"identity":identity,"issuer":issuer,"signed_artifact":root})
    } else {
        let mut args = vec![
            "image",
            "--image-src",
            "remote",
            "--offline-scan",
            "--disable-telemetry",
            "--no-progress",
            "--skip-version-check",
            "--skip-java-db-update",
            "--parallel",
            "2",
            "--max-image-size",
            "1GB",
            "--timeout",
            "40s",
            "--format",
            "cyclonedx",
        ];
        if scan == "advisories" {
            args.extend(["--scanners", "vuln"]);
        }
        args.push(&platform);
        let raw = run("trivy", &args)?;
        let report: Value = serde_json::from_slice(&raw)
            .map_err(|_| internal("Trivy returned an unreadable SBOM.".into()))?;
        summary(&report, scan == "advisories", offset)?
    };
    data["scan"] = json!(scan);
    data["image"] = json!(text);
    data["pinned"] = json!(format!("{}:{}@{digest}", image.source(), image.tag));
    data["architecture"] = json!(arch);
    data["artifact_digest"] = json!(index);
    let output = data.to_string();
    Ok((data, output))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identity_is_an_exact_workflow_and_results_are_not_inferred() {
        assert!(workflow(
            "https://github.com/one/two/.github/workflows/release.yml@refs/tags/v1"
        ));
        for id in [
            "https://github.com/one/two/.github/workflows/*.yml@refs/tags/v1",
            "https://github.com.other.org/one/two/.github/workflows/c.yml@refs/tags/v1",
            "--key",
        ] {
            assert!(!workflow(id));
        }
        assert!(summary(&json!({}), true, 0).is_err());
        let d = json!({"bomFormat":"CycloneDX","components":[{"name":"db","version":"1"}],"vulnerabilities":[{"id":"low","ratings":[{"severity":"low"}]},{"id":"urgent","ratings":[{"severity":"critical"}]}]});
        let inv = summary(&d, false, 0).unwrap();
        assert!(inv.get("findings").is_none());
        assert_eq!(inv["inventory"][0]["name"], "db");
        assert_eq!(summary(&d, true, 0).unwrap()["findings"][0]["id"], "urgent");
    }
}
