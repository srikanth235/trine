//! What only a Linux box can have wrong.
use super::{Check, bad, good, said, service, version, warn};
use std::{fs, path::PathBuf};
use trine_core::paths::Paths;

pub const RESTART: &str = "sudo systemctl restart trine-engine trine-web trine-door";
/// What mends names like `app.localhost`.
pub const NAMES: &str = " Installing libnss-myhostname (apt) or systemd-resolved mends it.";
/// Tools that come with Trine, besides restic.
pub const BROUGHT: &[&str] = &[];
const ARM: bool = cfg!(target_arch = "aarch64");
const PROCESSOR: &str = if ARM { "64-bit ARM" } else { "x86-64" };

pub fn before(_: &Paths) -> Vec<Check> {
    vec![
        system(),
        kvm(),
        kernel(&read("/proc/sys/kernel/osrelease")),
        limits(&read("/sys/fs/cgroup/cgroup.controllers")),
        tools(),
    ]
}
pub fn after() -> Vec<Check> {
    vec![clock(), guard()]
}
fn read(path: &str) -> String {
    fs::read_to_string(path).unwrap_or_default()
}
fn system() -> Check {
    if !trine_core::paths::systemd() {
        return good(
            "system",
            format!("{PROCESSOR} without systemd. Trine runs with `trine serve`."),
        );
    }
    let said = said("systemctl", &["--version"]).unwrap_or_default();
    let (major, _) = version(
        said.lines()
            .next()
            .unwrap_or_default()
            .trim_start_matches("systemd "),
    );
    if major < 249 {
        return bad(
            "system",
            format!(
                "systemd {major} is too old. Trine needs 249 or newer: Debian 12, Ubuntu 22.04 or a current Fedora."
            ),
        );
    }
    good("system", format!("{PROCESSOR} with systemd {major}."))
}

/// Why there is no `/dev/kvm`, from what the processor says about itself.
fn no_kvm(cpuinfo: &str) -> &'static str {
    // An ARM processor doesn't say.
    if ARM {
        return "This system has no /dev/kvm, so no apps can run. Raspberry Pi OS (64-bit) has it on a Pi 4 or newer. Rented ARM servers mostly don't, unless they are bare metal.";
    }
    let flag = |name| cpuinfo.split_whitespace().any(|f| f == name);
    if flag("vmx") || flag("svm") {
        "The processor can virtualise, but /dev/kvm is missing. Run `sudo modprobe kvm_intel` or `sudo modprobe kvm_amd`, then `sudo dmesg | grep -i kvm`. If it says disabled by BIOS, turn on virtualisation (Intel VT-x or AMD SVM) in the BIOS settings."
    } else if flag("hypervisor") {
        "This is a virtual machine without nested virtualisation, so no apps can run. On your own hypervisor, turn on nested virtualisation for this VM. Many rented servers (VPS) don't offer it: use one that does, or real hardware."
    } else {
        "The processor's virtualisation is turned off or missing. Turn on Intel VT-x or AMD SVM in the BIOS settings."
    }
}
fn kvm() -> Check {
    match trine_host::isolation() {
        Ok(trine_host::IsolationKind::Container(runtime)) => good(
            "isolation",
            format!(
                "Apps run as {} containers, because this box has no /dev/kvm. They share the host kernel.",
                runtime.program()
            ),
        ),
        Ok(trine_host::IsolationKind::Kvm) => match trine_host::kvm_permissions() {
            Ok(true) => good(
                "kvm",
                "App runners have read and write permissions on /dev/kvm.",
            ),
            Ok(false) => bad(
                "kvm",
                "Check that the kvm group exists and /dev/kvm belongs to it with mode 660. Run `sudo udevadm trigger /dev/kvm`, or restart the box.",
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                bad("kvm", no_kvm(&read("/proc/cpuinfo")))
            }
            Err(e) => bad("kvm", format!("Could not check KVM permissions. {e}")),
        },
        Err(e) => bad("isolation", e),
    }
}
fn kernel(release: &str) -> Check {
    let release = release.trim();
    if version(release) < (5, 15) {
        bad(
            "kernel",
            format!("Linux {release} is older than 5.15. Update the system."),
        )
    } else {
        good("kernel", format!("Linux {release}."))
    }
}
/// Raspberry Pi OS starts with memory limits turned off, and systemd then ignores ours.
fn limits(controllers: &str) -> Check {
    if controllers.split_whitespace().any(|c| c == "memory") {
        return good(
            "limits",
            "The system can limit how much memory an app takes.",
        );
    }
    warn(
        "limits",
        "The system doesn't limit how much memory a program takes, so nothing stops a virtual machine that misbehaves from taking more than its share. On a Raspberry Pi, add ` cgroup_enable=memory` to the end of the one line in /boot/firmware/cmdline.txt, then restart it.",
    )
}
/// Debian keeps some tools where a user's PATH doesn't look.
fn find(tool: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain(["/usr/sbin".into(), "/sbin".into()])
        .map(|dir| dir.join(tool))
        .find(|file| file.is_file())
}
fn tools() -> Check {
    if matches!(
        trine_host::isolation(),
        Ok(trine_host::IsolationKind::Container(_))
    ) {
        let runtime = match trine_host::isolation() {
            Ok(trine_host::IsolationKind::Container(runtime)) => runtime.program(),
            _ => "podman",
        };
        return if find(runtime).is_some() && find("nsenter").is_some() {
            good("tools", format!("{runtime} and nsenter are installed."))
        } else {
            bad(
                "tools",
                format!("Missing {runtime} or nsenter. Install Podman and util-linux."),
            )
        };
    }
    let needed = [
        ("mksquashfs", "squashfs-tools"),
        ("mkfs.ext4", "e2fsprogs"),
        ("e2fsck", "e2fsprogs"),
        ("resize2fs", "e2fsprogs"),
    ];
    let missing: Vec<_> = needed
        .iter()
        .filter(|(tool, _)| find(tool).is_none())
        .map(|(tool, package)| format!("{tool} (package {package})"))
        .collect();
    if missing.is_empty() {
        good("tools", "squashfs-tools and e2fsprogs are installed.")
    } else {
        bad(
            "tools",
            format!(
                "Missing: {}. Install the package with apt or dnf.",
                missing.join(", ")
            ),
        )
    }
}

pub fn services() -> Vec<Check> {
    if !trine_core::paths::systemd() {
        let paths = Paths::default();
        let running = paths.pid().is_file()
            && fs::read_to_string(paths.pid())
                .ok()
                .and_then(|t| t.trim().parse::<i32>().ok())
                .is_some_and(|pid| unsafe { libc::kill(pid, 0) } == 0);
        return ["engine", "web", "proxy", "door"]
            .into_iter()
            .map(|part| {
                service(
                    part,
                    running && (part != "engine" || paths.engine().exists()),
                )
            })
            .collect();
    }
    let look = |part| {
        let state = said("systemctl", &["is-active", &format!("trine-{part}")]);
        service(part, state.as_deref() == Some("active"))
    };
    let mut checks = vec![look("engine"), look("web"), look("proxy"), look("door")];
    let failed = said(
        "systemctl",
        &[
            "list-units",
            "--state=failed",
            "--plain",
            "--no-legend",
            "trine-app@*",
        ],
    )
    .unwrap_or_default();
    for unit in failed.lines().filter_map(|l| l.split_whitespace().next()) {
        let app = unit
            .trim_start_matches("trine-app@")
            .trim_end_matches(".service");
        checks.push(warn(
            "app",
            format!("{app} is down. `trine logs {app}` says why."),
        ));
    }
    checks
}
fn clock() -> Check {
    match said(
        "timedatectl",
        &["show", "--property=NTPSynchronized", "--value"],
    )
    .as_deref()
    {
        Some("yes") => good("clock", "The clock is set from the network."),
        Some("no") => warn(
            "clock",
            "The clock isn't set from the network, so certificates and backup times may be wrong. Try: sudo timedatectl set-ntp true",
        ),
        _ => warn(
            "clock",
            "Can't tell whether the clock is right. Check it with `date`.",
        ),
    }
}
/// SELinux and AppArmor can forbid what the units allow. Only root can read what they refused.
fn guard() -> Check {
    let refused = said(
        "journalctl",
        &[
            "--dmesg",
            "--since=-1d",
            "--quiet",
            "--no-pager",
            "--grep=(apparmor=\"DENIED\"|avc: +denied).*trine",
        ],
    )
    .and_then(|text| text.lines().last().map(str::to_owned));
    if let Some(last) = refused {
        return warn(
            "security",
            format!("The system's security module refused something of Trine's today: {last}"),
        );
    }
    if read("/sys/fs/selinux/enforce").trim() == "1" {
        good(
            "security",
            "SELinux is on. If apps don't start, look at `sudo ausearch -m avc -ts recent`.",
        )
    } else {
        good(
            "security",
            "No refusals from SELinux or AppArmor that can be seen from here.",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{super::State, *};

    #[test]
    fn missing_memory_limits_are_a_warning() {
        assert_eq!(limits("cpuset cpu io memory pids\n").state, State::Ok);
        assert_eq!(limits("cpuset cpu io pids\n").state, State::Warn);
    }
    #[test]
    #[cfg(target_arch = "x86_64")]
    fn missing_kvm_is_explained_by_what_the_processor_says() {
        assert!(no_kvm("flags : fpu vmx").contains("modprobe"));
        assert!(no_kvm("flags : fpu hypervisor").contains("nested"));
        assert!(no_kvm("flags : fpu").contains("BIOS"));
    }
    #[test]
    fn an_old_kernel_is_refused() {
        assert_eq!(kernel("5.10.0-28-amd64\n").state, State::Fail);
        assert_eq!(kernel("6.8.0-49-generic\n").state, State::Ok);
    }
}
