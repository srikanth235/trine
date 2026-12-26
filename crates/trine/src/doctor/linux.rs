//! What only a Linux box can have wrong.
use super::{Check, bad, executable, good, said, service, version, warn};
use std::{
    fs,
    io::{self, Read},
    os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
    path::Path,
};
use trine_core::paths::Paths;
use trine_host::{IsolationKind, Runtime};

fn standalone(paths: &Paths) -> bool {
    !trine_core::paths::systemd() || paths.run.join("serve.sock").exists()
}
pub fn restart() -> &'static str {
    if !standalone(&Paths::default()) {
        "Run `sudo systemctl restart trine-engine trine-web trine-proxy trine-door`."
    } else if Path::new("/run/systemd/system").is_dir()
        && Path::new("/etc/trine/standalone-data").is_file()
    {
        "Run `sudo systemctl restart trine-standalone`."
    } else {
        "Run `sudo trine serve --stop` and `sudo trine serve` with the same folders as before."
    }
}
/// What mends names like `app.localhost`.
pub const NAMES: &str = " Installing libnss-myhostname (apt) or systemd-resolved mends it.";
/// Tools that come with Trine, besides restic.
pub const BROUGHT: &[&str] = &[];
const ARM: bool = cfg!(target_arch = "aarch64");
const PROCESSOR: &str = if ARM { "64-bit ARM" } else { "x86-64" };

pub fn before(paths: &Paths) -> (Vec<Check>, bool) {
    let standalone = standalone(paths);
    let mut checks = vec![
        system(standalone),
        kernel(&read("/proc/sys/kernel/osrelease")),
        limits(&read("/sys/fs/cgroup/cgroup.controllers")),
    ];
    let selected = if standalone {
        trine_host::standalone_isolation().map(IsolationKind::Container)
    } else {
        trine_host::isolation()
    };
    let vm = matches!(selected, Ok(IsolationKind::Kvm));
    match selected {
        Ok(kind) => {
            checks.push(isolation(kind));
            checks.push(tools(kind, find));
            if let IsolationKind::Container(runtime) = kind {
                checks.push(match trine_host::quota_ready() {
                    Ok(()) => good(
                        "storage",
                        "Per-app ext4 storage tools and loop device access are available.",
                    ),
                    Err(e) if unsafe { libc::geteuid() } != 0 => {
                        warn("storage", format!("{e} Check with sudo trine doctor."))
                    }
                    Err(e) => bad("storage", e),
                });
                if !find("ip") {
                    checks.push(warn(
                        "tools",
                        "Install iproute2 if the container runtime leaves loopback down.",
                    ));
                }
                checks.push(if unsafe { libc::geteuid() } == 0 {
                    match trine_host::image_runtime::status(paths, runtime) {
                        Ok(limit) => good(
                            "runtime",
                            format!(
                                "Trine's private {} image store has a {limit} MiB limit.",
                                runtime.program()
                            ),
                        ),
                        Err(e) => bad("runtime", format!("{e} {}", restart())),
                    }
                } else {
                    warn(
                        "runtime",
                        "Use sudo trine doctor to check the private image store.",
                    )
                });
            }
        }
        Err(e) => {
            checks.push(bad("isolation", e));
            if !standalone && !Path::new("/dev/kvm").exists() {
                checks.push(bad("kvm", no_kvm(&read("/proc/cpuinfo"))));
            }
        }
    }
    (checks, vm)
}
pub fn after() -> Vec<Check> {
    vec![clock(), guard()]
}
fn read(path: &str) -> String {
    fs::read_to_string(path).unwrap_or_default()
}
fn system(standalone: bool) -> Check {
    if standalone {
        return good(
            "system",
            format!("{PROCESSOR} with the `trine serve` supervisor."),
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
fn isolation(kind: IsolationKind) -> Check {
    match kind {
        IsolationKind::Container(runtime) => good(
            "isolation",
            format!(
                "Apps use {} containers and share the host kernel.",
                runtime.program()
            ),
        ),
        IsolationKind::Kvm => match trine_host::kvm_permissions() {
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
/// Match the engine's search path. The owner's shell may have additional programs.
pub fn find(tool: &str) -> bool {
    let dirs = [
        "/usr/lib/trine",
        "/usr/local/sbin",
        "/usr/local/bin",
        "/usr/sbin",
        "/usr/bin",
        "/sbin",
        "/bin",
    ];
    dirs.iter()
        .any(|dir| executable(&Path::new(dir).join(tool)))
        || (standalone(&Paths::default())
            && executable(&Path::new("/usr/local/lib/trine").join(tool)))
}
fn tools(kind: IsolationKind, has: impl Fn(&str) -> bool) -> Check {
    let needed: &[(&str, &str)] = match kind {
        IsolationKind::Container(Runtime::Docker) => &[
            ("docker", "Docker Engine"),
            ("dockerd", "Docker Engine"),
            ("containerd", "containerd"),
            ("timeout", "coreutils"),
            ("nsenter", "util-linux"),
            ("bash", "bash"),
        ],
        IsolationKind::Container(Runtime::Podman) => &[
            ("podman", "podman"),
            ("timeout", "coreutils"),
            ("nsenter", "util-linux"),
            ("bash", "bash"),
        ],
        IsolationKind::Kvm => &[
            ("mksquashfs", "squashfs-tools"),
            ("mkfs.ext4", "e2fsprogs"),
            ("e2fsck", "e2fsprogs"),
            ("resize2fs", "e2fsprogs"),
        ],
    };
    let missing: Vec<_> = needed
        .iter()
        .filter(|(tool, _)| !has(tool))
        .map(|(tool, package)| format!("{tool} (package {package})"))
        .collect();
    if missing.is_empty() {
        let tools = needed
            .iter()
            .map(|(tool, _)| *tool)
            .collect::<Vec<_>>()
            .join(", ");
        good("tools", format!("Installed programs include {tools}."))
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

fn locked_pid(file: fs::File) -> io::Result<u32> {
    if !matches!(file.try_lock_shared(), Err(fs::TryLockError::WouldBlock)) {
        return Err(io::Error::other("The supervisor's PID file is not locked."));
    }
    let mut text = String::new();
    file.take(32).read_to_string(&mut text)?;
    text.trim()
        .parse::<u32>()
        .ok()
        .filter(|&p| p > 0)
        .ok_or_else(|| io::Error::other("Invalid supervisor PID."))
}

fn running_parts(paths: &Paths) -> io::Result<(u32, Vec<String>)> {
    let socket = fs::symlink_metadata(paths.run.join("serve.sock"))?;
    if !socket.file_type().is_socket() || socket.uid() != 0 || socket.mode() & 0o077 != 0 {
        return Err(io::Error::other(
            "Expected a private supervisor socket owned by root.",
        ));
    }
    let file = fs::File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(paths.pid())?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.uid() != 0 || meta.len() > 32 {
        return Err(io::Error::other("Expected the supervisor's PID file."));
    }
    let pid = locked_pid(file)?;
    let program = fs::read_link(format!("/proc/{pid}/exe"))?;
    let children = fs::read_to_string(format!("/proc/{pid}/task/{pid}/children"))?;
    let mut parts = vec![];
    for child in children.split_whitespace() {
        // A child that just exited may be about to restart.
        if let Ok(argv) = fs::read(format!("/proc/{child}/cmdline"))
            && let Some(part) = part(&argv, &program)
        {
            parts.push(part.to_owned());
        }
    }
    Ok((pid, parts))
}

fn part<'a>(argv: &'a [u8], program: &Path) -> Option<&'a str> {
    let mut args = argv.strip_suffix(&[0])?.split(|&c| c == 0);
    let exe = args.next()?;
    let role = std::str::from_utf8(args.next()?).ok()?;
    (exe == program.as_os_str().as_encoded_bytes() && args.next().is_none()).then_some(role)
}

fn can_enter_network(status: &str) -> Option<bool> {
    // nsenter needs CAP_SYS_ADMIN. A supervisor cannot give its children
    // a capability absent from the Linux capability bounding set.
    const SYS_ADMIN: u64 = 1 << 21;
    let bound = status
        .lines()
        .find_map(|line| line.strip_prefix("CapBnd:"))?;
    Some(u64::from_str_radix(bound.trim(), 16).ok()? & SYS_ADMIN != 0)
}
fn supervised(paths: &Paths) -> Vec<Check> {
    match running_parts(paths) {
        Ok((pid, running)) => {
            let mut checks: Vec<_> = ["engine", "web", "proxy", "door"]
                .into_iter()
                .map(|part| service(part, running.iter().any(|arg| arg == part)))
                .collect();
            if can_enter_network(&read(&format!("/proc/{pid}/status"))) == Some(false) {
                checks.push(bad("isolation", "The supervisor cannot enter private container networks. Run Trine on a Linux host or VM that supports local network namespaces."));
            }
            checks
        }
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => vec![warn(
            "service",
            "Run `sudo trine doctor` to check the supervisor's private process records. The engine and dashboard are tested separately.",
        )],
        Err(e) => vec![bad(
            "service",
            format!("Cannot verify the standalone supervisor. {e} {}", restart()),
        )],
    }
}

pub fn services() -> Vec<Check> {
    let paths = Paths::default();
    if standalone(&paths) {
        return supervised(&paths);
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
    fn container_checks_cover_the_selected_runtime_and_namespace_tools() {
        let docker = IsolationKind::Container(Runtime::Docker);
        let selected = isolation(docker);
        assert!(!selected.text.contains("no /dev/kvm"));
        let has = |name: &str| {
            matches!(
                name,
                "docker" | "dockerd" | "containerd" | "timeout" | "nsenter" | "bash"
            )
        };
        assert_eq!(tools(docker, has).state, State::Ok);
        assert_eq!(tools(IsolationKind::Kvm, has).state, State::Fail);
        for missing in [
            "docker",
            "dockerd",
            "containerd",
            "timeout",
            "nsenter",
            "bash",
        ] {
            let check = tools(docker, |name| name != missing);
            assert_eq!(check.state, State::Fail);
            assert!(check.text.contains(missing));
            assert!(!check.text.contains("podman"));
        }
        let podman = IsolationKind::Container(Runtime::Podman);
        let podman_tools = |name: &str| matches!(name, "podman" | "timeout" | "nsenter" | "bash");
        assert_eq!(tools(podman, podman_tools).state, State::Ok);
        assert_eq!(tools(docker, podman_tools).state, State::Fail);
        assert_eq!(tools(podman, has).state, State::Fail);
    }

    #[test]
    fn supervisor_checks_never_trust_a_stale_pid() {
        let file = std::env::temp_dir().join(format!("trine-pid-{}", std::process::id()));
        let owner = fs::File::create_new(&file).unwrap();
        fs::write(&file, format!("{}\n", std::process::id())).unwrap();
        let pid = || locked_pid(fs::File::open(&file).unwrap());
        assert!(pid().is_err());
        owner.try_lock().unwrap();
        assert_eq!(pid().unwrap(), std::process::id());
        drop(owner);
        assert!(pid().is_err());
        fs::remove_file(file).unwrap();
    }

    #[test]
    fn only_direct_service_commands_count_as_running() {
        let trine = Path::new("/usr/bin/trine");
        assert_eq!(part(b"/usr/bin/trine\0proxy\0", trine), Some("proxy"));
        assert_eq!(part(b"/usr/bin/other\0proxy\0", trine), None);
        assert_eq!(part(b"/usr/bin/trine\0proxy\0arg\0", trine), None);
        assert_eq!(part(b"", trine), None);
    }

    #[test]
    fn a_supervisor_with_no_namespace_capability_is_reported() {
        assert_eq!(can_enter_network("CapBnd:\t0000000000200000\n"), Some(true));
        assert_eq!(
            can_enter_network("CapBnd:\t0000000000000001\n"),
            Some(false)
        );
        assert_eq!(can_enter_network(""), None);
    }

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
