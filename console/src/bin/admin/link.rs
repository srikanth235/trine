use super::*;
use trine_control::jobs::Job;
const INFO: &str = "/var/lib/trine-control/network.json";
fn jmap(method: &str, arg: Value) -> Result<Value> {
    let seed = fs::read(SEED)?;
    let admin = std::str::from_utf8(seed.get(..48).ok_or("Invalid seed")?)?;
    if !hex(admin, 48) {
        return Err("Invalid seed".into());
    }
    let payload=json!({"using":["urn:ietf:params:jmap:core","urn:stalwart:jmap"],"methodCalls":[[format!("x:{method}"),arg,"0"]]}).to_string();
    let mut c = Command::new("/usr/bin/curl");
    c.env_clear().args([
        "-qfsS",
        "--max-time",
        "20",
        "--max-filesize",
        "1000000",
        "--unix-socket",
        "/run/trine-vm-4/app.sock",
        "-H",
        "Content-Type: application/json",
        "--config",
        "-",
        "http://localhost/jmap/",
    ]);
    let mut child = c.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
    writeln!(
        child.stdin.take().ok_or("No request stream")?,
        "user = \"admin:{admin}\"\ndata = {}",
        json!(payload)
    )?;
    let out = child.wait_with_output()?;
    if !out.status.success() {
        return Err("Stalwart administration failed".into());
    }
    let response: Value = serde_json::from_slice(&out.stdout)?;
    let row = &response["methodResponses"][0];
    if row[0] == "error" {
        return Err(format!("Mail method {method} failed: {}", row[1]["type"]).into());
    }
    for key in ["notUpdated", "notCreated", "notDestroyed"] {
        if let Some(problem) = row[1][key].as_object().and_then(|v| v.values().next()) {
            return Err(format!("Mail operation {key} failed: {}", problem["type"]).into());
        }
    }
    Ok(row[1].clone())
}
fn objects(kind: &str) -> Result<Vec<Value>> {
    let out = jmap(
        &format!("{kind}/get"),
        json!({"ids":null,"properties":["id","name"]}),
    )?;
    out["list"]
        .as_array()
        .cloned()
        .ok_or_else(|| "Missing local directory".into())
}
fn domain() -> Result<String> {
    let objects = objects("Domain")?;
    objects
        .iter()
        .find(|a| a["name"] == "trine.home.arpa")
        .and_then(|a| a["id"].as_str())
        .map(String::from)
        .ok_or_else(|| "Unknown private domain".into())
}
pub fn preflight() -> Result {
    domain()?;
    let users = objects("Account")?;
    println!(
        "Private domain verified, {} accounts, dedicated identity exists = {}",
        users.len(),
        users.iter().any(|u| u["name"] == "forgejo")
    );
    Ok(())
}
fn vault() -> Result<Value> {
    Ok(trine_control::environment::read()?)
}
pub fn connected() -> Result<bool> {
    Ok(vault()?["smtp"].is_string())
}
fn password() -> Result<String> {
    let mut bytes = [0; 32];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
fn provision(v: &mut Value, enable: bool) -> Result {
    let key = password()?;
    let credentials = json!({"0":{"@type":"Password","secret":key}});
    let accounts = objects("Account")?;
    let existing = accounts
        .iter()
        .find(|u| u["name"] == "forgejo" || u["name"] == "forgejo@trine.home.arpa");
    if let Some(user) = existing {
        let id = user["id"].as_str().ok_or("Bad service account")?;
        if v["account"] != id {
            return Err("Would replace an unmanaged account".into());
        }
        let result = jmap(
            "Account/set",
            json!({"update":{(id):{"credentials":credentials}}}),
        )?;
        if result["updated"].get(id).is_none() {
            return Err("Credential rotation rejected".into());
        }
    } else if enable {
        let result = jmap(
            "Account/set",
            json!({"create":{"relay":{"@type":"User","name":"forgejo","domainId":domain()?,"description":"Trine Forgejo submission","credentials":credentials,"roles":{"@type":"User"},"permissions":{"@type":"Inherit"},"quotas":{"maxDiskQuota":16777216},"encryptionAtRest":{"@type":"Disabled"}}}}),
        )?;
        v["account"] = json!(
            result["created"]["relay"]["id"]
                .as_str()
                .ok_or("Missing new account ID")?
        );
    }
    v["smtp"] = if enable { json!(key) } else { Value::Null };
    v["generation"] = json!(v["generation"].as_u64().unwrap_or(0) + 1);
    v["changed"] = json!(now());
    super::recovery::store(&v)?;
    Ok(())
}
pub fn probe(id: u8) -> Result<String> {
    let mut s = UnixStream::connect(format!("/run/trine-vm-{id}/http.sock"))?;
    s.set_read_timeout(Some(Duration::from_secs(18)))?;
    s.write_all(b"TRINE LINK\n")?;
    let mut bytes = [0; 48];
    let n = s.read(&mut bytes)?;
    let raw = std::str::from_utf8(&bytes[..n])?;
    if !matches!(
        raw,
        "authenticated" | "denied" | "dns-failed" | "key-failed" | "smtp-failed" | "curl-failed"
    ) {
        return Err("Runtime lacks connector".into());
    }
    Ok(raw.to_string())
}
fn status(v: &Value, forward: &str, reverse: &str) -> Result {
    let data = json!({"enabled":v["smtp"].is_string(),"generation":v["generation"],"changed":v["changed"],"tested":now(),"forward":forward,"reverse":reverse});
    atomic(INFO, &serde_json::to_vec(&data)?, 0o644)
}
pub fn change(job: Job) -> Result<String> {
    use super::jobs::*;
    let m = Manifest::load()?;
    let mut v = vault()?;
    let on = v["smtp"].is_string();
    let enable = match job {
        Job::Connect {} if !on => true,
        Job::Rotate {} if on => true,
        Job::Disconnect {} if on => false,
        Job::Probe {} => on,
        _ => return Err("Action does not match current route".into()),
    };
    if (enable || matches!(job, Job::Probe {}))
        && !(3..=4).all(|i| m.app(i).is_some_and(|a| a.packaged))
    {
        return Err("Update both guest runtimes first".into());
    }
    if !matches!(job, Job::Probe {}) {
        if enable {
            require_active(3)?;
            require_active(4)?
        }
        if !enable {
            v["smtp"] = Value::Null;
            super::recovery::store(&v)?;
            status(&v, "revoking", "denied")?;
            ctl(&["stop", "trine-gate.service"])?;
        }
        maintenance(&mut v, enable)?;
        status(&v, "checking", "denied")?;
        ctl(&["stop", "trine-gate.service"])?;
        if active(3)? == "active" {
            atomic(PENDING, b"3", 0o600)?;
            stop(3)?;
            running(3)?;
            fs::remove_file(PENDING)?;
        }
    }
    let forward = probe(3)?;
    let reverse = probe(4)?;
    status(&v, &forward, &reverse)?;
    if reverse != "denied" || forward != if enable { "authenticated" } else { "denied" } {
        return Err(format!("Forward {forward}, reverse {reverse}").into());
    }
    Ok(if enable {
        "Private DNS and authenticated SMTP passed. Reverse route denied."
    } else {
        "Route closed. Both directions denied."
    }
    .into())
}
const SEED: &str = "/run/trine-maint/seed";
const SETUP: &str = "/run/systemd/system/trine-vm@4.service.d/zzzz-trine-setup.conf";
pub fn finish_setup() -> Result {
    use super::jobs::*;
    if Path::new(SETUP).try_exists()? || Path::new(SEED).try_exists()? {
        fs::remove_file(SETUP).or_else(ignore_missing)?;
        fs::remove_file(SEED).or_else(ignore_missing)?;
        ctl(&["daemon-reload"])?;
        if active(4)? == "active" {
            stop(4)?;
        }
        running(4)?;
        if Path::new(PENDING).exists() {
            fs::remove_file(PENDING)?;
        }
    }
    Ok(())
}
fn ignore_missing(e: io::Error) -> io::Result<()> {
    if e.kind() == io::ErrorKind::NotFound {
        Ok(())
    } else {
        Err(e)
    }
}
fn maintenance(v: &mut Value, enable: bool) -> Result {
    use super::jobs::*;
    require_active(4)?;
    let mut seed = vec![0; 4096];
    seed[..48].copy_from_slice(&password()?.as_bytes()[..48]);
    atomic(PENDING, b"4", 0o600)?;
    stop(4)?;
    atomic(SEED, &seed, 0o600)?;
    atomic(
        SETUP,
        b"[Service]\nLoadCredential=bootstrap:/run/trine-maint/seed\n",
        0o600,
    )?;
    let result = (|| -> Result {
        ctl(&["daemon-reload"])?;
        running(4)?;
        preflight()?;
        provision(v, enable)
    })();
    finish_setup()?;
    result
}
