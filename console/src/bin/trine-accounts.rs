use std::{
    env, fs,
    io::{IsTerminal, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let name = env::args().nth(1).ok_or("Account required")?;
    let path = std::path::Path::new("/home/pi/.config/trine/private.json");
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.nlink() != 1 || meta.uid() != 1000 || meta.mode() & 0o077 != 0 {
        return Err("Private account file required".into());
    }
    let data = fs::read(path)?;
    let mut v: serde_json::Value = serde_json::from_slice(&data)?;
    if name == "--enroll-opencode" {
        let pass = fs::read_to_string("oc/initial/auth")?;
        let pass = pass.trim();
        if pass.len() != 48 || !pass.bytes().all(|c| c.is_ascii_alphanumeric()) {
            return Err("Unexpected credential".into());
        }
        if v["opencode"].as_str() == Some(pass) {
            return Ok(());
        }
        if !v["opencode"].is_null() {
            return Err("Existing account differs".into());
        }
        v["opencode"] = serde_json::Value::String(pass.to_string());
        let stage = path.with_extension("new");
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&stage)?;
        file.write_all(&serde_json::to_vec(&v)?)?;
        file.sync_all()?;
        if fs::read(path)? != data {
            return Err("Account file changed".into());
        }
        fs::rename(stage, path)?;
        fs::File::open(path.parent().unwrap())?.sync_all()?;
    } else if matches!(
        name.as_str(),
        "owner" | "notes" | "forgejo" | "miniflux" | "opencode"
    ) && !std::io::stdout().is_terminal()
    {
        std::io::stdout().write_all(v[&name].as_str().ok_or("Missing account")?.as_bytes())?;
    } else {
        return Err("Use the private account launcher".into());
    }
    Ok(())
}
