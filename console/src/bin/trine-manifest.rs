use serde_json::json;
use std::{
    env, fs,
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    path::Path,
    thread,
    time::Duration,
};
use trine_control::{manifest::Manifest, valid};

fn shutdown(id: u8) -> io::Result<()> {
    if !valid(id) {
        return Err(io::Error::other("invalid slot"));
    }
    let Ok(pid) = env::var("MAINPID").unwrap_or_default().parse::<u32>() else {
        return Ok(());
    };
    let path = format!("/proc/{pid}");
    if !Path::new(&path).exists() {
        return Ok(());
    }
    let mut sock = UnixStream::connect(format!("/run/trine-vm-{id}/http.sock"))?;
    sock.set_read_timeout(Some(Duration::from_secs(2)))?;
    sock.write_all(b"TRINE EXIT\n")?;
    let mut ack = [0; 9];
    sock.read_exact(&mut ack)?;
    if ack != *b"stopping\n" {
        return Err(io::Error::other("shutdown not acknowledged"));
    }
    for _ in 0..280 {
        if !Path::new(&path).exists() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(100));
    }
    Err(io::Error::other("guest shutdown timed out"))
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    match args.as_slice() {
        [cmd, id] if cmd == "shutdown" => shutdown(id.parse()?)?,
        [cmd, file] if cmd == "plan" || cmd == "check" => {
            let manifest = Manifest::parse(&fs::read_to_string(file)?)?;
            if cmd == "check" {
                println!("Valid Trine v1 manifest, {} apps", manifest.apps.len());
                return Ok(());
            }
            let units = manifest
                .apps
                .iter()
                .map(|a| json!({"id":a.id,"bundle":a.profile.bundle(),"config":a.drop_in()}))
                .collect::<Vec<_>>();
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({"manifest":manifest,"units":units}))?
            )
        }
        _ => return Err("usage: trine-manifest check|plan FILE".into()),
    }
    Ok(())
}
