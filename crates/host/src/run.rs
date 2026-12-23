//! Running the system's own programs.
use std::{io, process::Command};
use trine_core::host::Result;

/// Runs a program to its end and returns what it printed.
pub fn run(program: &str, args: &[&str]) -> Result<String> {
    let (code, out, error) = run_any(program, args)?;
    if code == Some(0) {
        Ok(out)
    } else {
        Err(format!("{program} failed: {}", error.trim()))
    }
}
/// Like [`run`], for programs whose exit code says more than yes or no.
pub fn run_any(program: &str, args: &[&str]) -> Result<(Option<i32>, String, String)> {
    let output = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| missing(program, e))?;
    let text = |bytes| String::from_utf8_lossy(bytes).into_owned();
    Ok((
        output.status.code(),
        text(&output.stdout),
        text(&output.stderr),
    ))
}
pub fn missing(program: &str, error: io::Error) -> String {
    if error.kind() != io::ErrorKind::NotFound {
        return format!("{program} could not run: {error}");
    }
    let package = match program {
        "mksquashfs" => "squashfs-tools (4.5 or newer)",
        "mkfs.ext4" | "e2fsck" | "resize2fs" => "e2fsprogs",
        other => other,
    };
    format!("{program} isn't here. Install {package} on this box.")
}
