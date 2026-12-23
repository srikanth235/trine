//! What only a Mac can have wrong. It has not run on a real Mac yet.
use super::{Check, bad, good, said, service, version, warn};
use trine_core::{launchd, paths::Paths};

pub const RESTART: &str = "sudo launchctl kickstart -k system/trine.engine && sudo launchctl kickstart -k system/trine.web";
pub const NAMES: &str = "";
/// A Mac has none of these, so they come with Trine.
pub const BROUGHT: &[&str] = &["sqfstar", "mkfs.ext4", "e2fsck", "resize2fs"];

pub fn before(_: &Paths) -> Vec<Check> {
    let machine = match trine_host::can_run() {
        Ok(()) => good("machine", "This Mac can run virtual machines."),
        Err(e) => bad("machine", e),
    };
    vec![system(), machine]
}
pub fn services() -> Vec<Check> {
    let look = |part| service(part, launchd::runs("system", &format!("trine.{part}")));
    vec![look("engine"), look("web"), look("proxy"), look("door")]
}
pub fn after() -> Vec<Check> {
    vec![awake(), restarts()]
}

fn system() -> Check {
    let release = said("/usr/bin/sw_vers", &["-productVersion"]).unwrap_or_default();
    if std::env::consts::ARCH != "aarch64" {
        bad(
            "system",
            "Trine needs a Mac with Apple silicon, an M1 or newer.",
        )
    } else if version(&release).0 < 15 {
        bad(
            "system",
            format!("macOS {release} is too old. Trine needs macOS 15 or newer."),
        )
    } else {
        good("system", format!("Apple silicon with macOS {release}."))
    }
}
/// Apps stop while the Mac sleeps.
fn awake() -> Check {
    if !launchd::runs("system", "trine.awake") {
        return warn(
            "sleep",
            "Nothing keeps this Mac awake, and apps stop while it sleeps. Try: sudo launchctl kickstart system/trine.awake",
        );
    }
    let power = said("/usr/bin/pmset", &["-g", "batt"]).unwrap_or_default();
    if power.contains("Battery Power") {
        return warn(
            "sleep",
            "This Mac runs on its battery. It will sleep, and its apps stop then. Plug it in.",
        );
    }
    good(
        "sleep",
        "Trine keeps this Mac awake while it is plugged in and open.",
    )
}
/// Whether it comes back by itself after a power cut.
fn restarts() -> Check {
    let locked = said("/usr/bin/fdesetup", &["status"]).unwrap_or_default();
    if locked.contains("FileVault is On") {
        return warn(
            "restarts",
            "FileVault is on. After a restart nothing runs until someone types their password at this Mac.",
        );
    }
    let power = said("/usr/bin/pmset", &["-g"]).unwrap_or_default();
    // Laptops have no such setting.
    let off = |line: &str| {
        let mut words = line.split_whitespace();
        words.next() == Some("autorestart") && words.next() == Some("0")
    };
    if power.lines().any(off) {
        return warn(
            "restarts",
            "This Mac stays off after a power cut. To change that: sudo pmset -a autorestart 1",
        );
    }
    good("restarts", "This Mac comes back by itself after a restart.")
}
