//! `trine doctor`: what is wrong with this box, in plain words, and how to mend it. It only looks,
//! and needs no rights.
use crate::commands::print;
use serde::Serialize;
use std::{
    ffi::CString,
    fs,
    io::{BufRead, BufReader, Write},
    net::{IpAddr, SocketAddr, ToSocketAddrs},
    os::unix::{fs::MetadataExt, net::UnixStream},
    path::{Path, PathBuf},
    process::{Command, ExitCode},
    time::Duration,
};
use trine_core::{
    api::{Envelope, Request},
    config::Config,
    paths::Paths,
};

#[derive(Serialize, Debug, PartialEq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum State {
    Ok,
    Warn,
    Fail,
}
#[derive(Serialize, Debug)]
struct Check {
    name: &'static str,
    state: State,
    text: String,
}
fn good(name: &'static str, text: impl Into<String>) -> Check {
    check(name, State::Ok, text)
}
fn warn(name: &'static str, text: impl Into<String>) -> Check {
    check(name, State::Warn, text)
}
fn bad(name: &'static str, text: impl Into<String>) -> Check {
    check(name, State::Fail, text)
}
fn check(name: &'static str, state: State, text: impl Into<String>) -> Check {
    Check {
        name,
        state,
        text: text.into(),
    }
}

/// Exits with 1 when something is broken. Warnings don't count.
pub fn run(json: bool) -> ExitCode {
    let checks = checks(&Paths::default());
    let broken = checks.iter().filter(|c| c.state == State::Fail).count();
    let doubts = checks.iter().filter(|c| c.state == State::Warn).count();
    if json {
        print(&serde_json::json!({ "checks": checks }).to_string());
    } else {
        for c in &checks {
            let mark = match c.state {
                State::Ok => "ok  ",
                State::Warn => "warn",
                State::Fail => "FAIL",
            };
            print(&format!("{mark}  {:9} {}", c.name, c.text));
        }
        print(&match (broken, doubts) {
            (0, 0) => "\nEverything looks right.".into(),
            (0, n) => format!("\nNothing is broken. Look at the {n} marked warn."),
            (n, _) => format!("\n{n} to mend, marked FAIL."),
        });
    }
    ExitCode::from(u8::from(broken > 0))
}

fn checks(paths: &Paths) -> Vec<Check> {
    let (config, config_check) = match Config::load(&paths.config) {
        Ok(config) => {
            let at = format!("Trine listens on {} as {}.", config.listen, config.url);
            (config, good("config", at))
        }
        Err(e) => {
            let text =
                format!("{e} Correct it, then: sudo systemctl restart trine-web trine-engine");
            (Config::default(), bad("config", text))
        }
    };
    let mut checks = vec![
        system(),
        kvm(),
        kernel(&read("/proc/sys/kernel/osrelease")),
        memory(&read("/proc/meminfo")),
        disk(&paths.state),
        files(),
        users(&read("/etc/passwd")),
        tools(),
        config_check,
    ];
    checks.extend(units());
    checks.push(engine(&paths.engine()));
    checks.push(web(&config));
    checks.push(names(&config));
    checks.push(clock());
    checks.push(guard());
    checks
}
fn read(path: &str) -> String {
    fs::read_to_string(path).unwrap_or_default()
}
/// What a program says, when it could be run and was content.
fn said(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}
/// The first numbers of a version, such as 6 and 8 of "6.8.0-49-generic".
fn version(text: &str) -> (u32, u32) {
    let mut numbers = text
        .split(|c: char| !c.is_ascii_digit())
        .map(|n| n.parse().unwrap_or(0));
    (numbers.next().unwrap_or(0), numbers.next().unwrap_or(0))
}

fn system() -> Check {
    if std::env::consts::ARCH != "x86_64" {
        return bad("system", "Trine needs an x86-64 machine.");
    }
    if !Path::new("/run/systemd/system").is_dir() {
        return bad(
            "system",
            "systemd isn't running this box. Trine needs it, so a container or WSL without systemd won't do.",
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
    good("system", format!("x86-64 with systemd {major}."))
}

/// Why there is no `/dev/kvm`, from what the processor says about itself.
fn no_kvm(cpuinfo: &str) -> &'static str {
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
    let Ok(device) = fs::metadata("/dev/kvm") else {
        return bad("kvm", no_kvm(&read("/proc/cpuinfo")));
    };
    // Each app's user gets in by being in the group `kvm`.
    let groups = read("/etc/group");
    let kvm = groups.lines().find_map(|line| {
        let mut parts = line.strip_prefix("kvm:")?.split(':');
        parts.nth(1)?.parse::<u32>().ok()
    });
    let open = device.mode() & 0o006 == 0o006;
    if open || (kvm == Some(device.gid()) && device.mode() & 0o060 == 0o060) {
        good("kvm", "/dev/kvm is there.")
    } else {
        bad(
            "kvm",
            "Apps can't open /dev/kvm: it should belong to the group kvm with mode 660. Run `sudo udevadm trigger /dev/kvm`, or restart the box.",
        )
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
fn memory(meminfo: &str) -> Check {
    let mib = |name: &str| {
        let line = meminfo.lines().find_map(|l| l.strip_prefix(name));
        line.and_then(|l| l.split_whitespace().next()?.parse::<u64>().ok())
            .unwrap_or(0)
            / 1024
    };
    let (total, free) = (mib("MemTotal:"), mib("MemAvailable:"));
    let text = format!("{free} MiB of {total} MiB of memory are free.");
    if total < 1800 {
        bad(
            "memory",
            format!("{text} Apps need more than this. 4 GiB is a fair start."),
        )
    } else if free < 512 {
        warn(
            "memory",
            format!("{text} Stop an app you don't use, or add memory."),
        )
    } else {
        good("memory", text)
    }
}
/// Free MiB where `path` is, or where it will be.
fn free_mib(path: &Path) -> Option<u64> {
    let there = path.ancestors().find(|p| p.exists())?;
    let there = CString::new(there.as_os_str().as_encoded_bytes()).ok()?;
    // SAFETY: a zeroed struct is valid, and the path is a string that ends.
    let mut about: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: as above.
    let failed = unsafe { libc::statvfs(there.as_ptr(), &mut about) } != 0;
    (!failed).then(|| (about.f_bavail * about.f_frsize) >> 20)
}
fn disk(state: &Path) -> Check {
    let Some(free) = free_mib(state) else {
        return warn(
            "disk",
            format!("Can't tell how much room {} has.", state.display()),
        );
    };
    let text = format!("{} GiB free for {}.", free / 1024, state.display());
    if free < 2048 {
        bad(
            "disk",
            format!("{text} Too little to install or update an app. Make room."),
        )
    } else if free < 10240 {
        warn(
            "disk",
            format!("{text} Apps and their copies will soon need more."),
        )
    } else {
        good("disk", text)
    }
}
fn files() -> Check {
    let missing: Vec<_> = [
        "/usr/lib/trine/trine-runner",
        "/usr/lib/trine/vmlinux",
        "/usr/lib/trine/initramfs",
        "/usr/share/trine/web/index.html",
    ]
    .into_iter()
    .filter(|f| !Path::new(f).is_file())
    .collect();
    if missing.is_empty() {
        good("files", "Trine's own files are in place.")
    } else {
        bad(
            "files",
            format!(
                "Missing: {}. Install the Trine package again.",
                missing.join(", ")
            ),
        )
    }
}
fn users(passwd: &str) -> Check {
    let missing: Vec<_> = ["trine-web", "trine-proxy"]
        .into_iter()
        .filter(|user| !passwd.lines().any(|l| l.split(':').next() == Some(user)))
        .collect();
    if missing.is_empty() {
        good("users", "The users trine-web and trine-proxy exist.")
    } else {
        bad(
            "users",
            format!(
                "Missing the user {}. Run: sudo systemd-sysusers",
                missing.join(" and ")
            ),
        )
    }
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
    let needed = [
        ("sqfstar", "squashfs-tools"),
        ("mkfs.ext4", "e2fsprogs"),
        ("e2fsck", "e2fsprogs"),
        ("resize2fs", "e2fsprogs"),
        ("restic", "restic"),
    ];
    let missing: Vec<_> = needed
        .iter()
        .filter(|(tool, _)| find(tool).is_none())
        .map(|(tool, package)| format!("{tool} (package {package})"))
        .collect();
    if missing.is_empty() {
        good(
            "tools",
            "squashfs-tools, e2fsprogs and restic are installed.",
        )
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

fn units() -> Vec<Check> {
    let mut checks: Vec<Check> = ["trine-engine", "trine-web", "trine-proxy"]
        .into_iter()
        .map(|unit| {
            let state = Command::new("systemctl")
                .args(["is-active", unit])
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
                .unwrap_or_default();
            if state == "active" {
                good("service", format!("{unit} runs."))
            } else {
                bad("service", format!("{unit} doesn't run. `journalctl -u {unit} -n 50` says why. Then: sudo systemctl restart {unit}"))
            }
        })
        .collect();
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
fn engine(socket: &Path) -> Check {
    let answer = || -> std::io::Result<bool> {
        let mut stream = UnixStream::connect(socket)?;
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        let ask = Envelope {
            token: String::new(),
            request: Request::Status,
        };
        writeln!(stream, "{}", serde_json::to_string(&ask)?)?;
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line)?;
        // Without a token it refuses, which shows that it is there.
        Ok(line.contains("\"reply\""))
    };
    match answer() {
        Ok(true) => good("socket", "The engine answers on its socket."),
        _ => bad(
            "socket",
            format!(
                "The engine doesn't answer on {}. `journalctl -u trine-engine -n 50` says why.",
                socket.display()
            ),
        ),
    }
}

/// The address to try on the box itself for one that is listened on.
fn here(listen: SocketAddr) -> SocketAddr {
    let ip = match listen.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4([127, 0, 0, 1].into()),
        IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(std::net::Ipv6Addr::LOCALHOST),
        ip => ip,
    };
    SocketAddr::new(ip, listen.port())
}
/// The name and port of the configured address.
fn host_port(url: &str) -> (&str, u16) {
    let (scheme, host) = url.split_once("://").unwrap_or(("http", url));
    let usual = if scheme == "https" { 443 } else { 80 };
    match host.rsplit_once(':') {
        Some((name, port)) if !port.ends_with(']') => (name, port.parse().unwrap_or(usual)),
        _ => (host, usual),
    }
}
fn web(config: &Config) -> Check {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(10)))
        .proxy(None)
        .build()
        .into();
    let host = config.url.split_once("://").map_or("", |(_, h)| h);
    let local = format!("http://{}/", here(config.listen));
    if let Err(e) = agent.get(&local).header("Host", host).call() {
        return bad(
            "web",
            format!(
                "The dashboard doesn't answer on {local}: {e}. `journalctl -u trine-web -n 50` says why."
            ),
        );
    }
    let (name, _) = host_port(&config.url);
    if name == "localhost" {
        return good(
            "web",
            "The dashboard answers. From another computer: trine connect USER@THIS-BOX",
        );
    }
    match agent.get(&config.url).call() {
        Ok(_) => good("web", format!("The dashboard answers at {}.", config.url)),
        Err(e) => warn(
            "web",
            format!(
                "The dashboard answers on the box, but {} didn't from here: {e}. Check the DNS name, the proxy or VPN in between, and the firewall.",
                config.url
            ),
        ),
    }
}
fn names(config: &Config) -> Check {
    let (host, port) = host_port(&config.url);
    if host.trim_matches(['[', ']']).parse::<IpAddr>().is_ok() {
        return bad(
            "names",
            "`url` is an IP address, so apps have no name below it and can't be opened. Use a name: see docs/access.md.",
        );
    }
    let app = format!("trine-doctor.{host}");
    let found: Vec<_> = (app.as_str(), port)
        .to_socket_addrs()
        .map(Iterator::collect)
        .unwrap_or_default();
    let local = host == "localhost";
    if local && !found.is_empty() && found.iter().all(|a| a.ip().is_loopback()) {
        good("names", "Names like app.localhost lead to this box.")
    } else if local {
        warn(
            "names",
            "Names like app.localhost don't resolve here. Browsers manage without; other programs on the box may not. Installing libnss-myhostname (apt) or systemd-resolved mends it.",
        )
    } else if found.is_empty() {
        bad(
            "names",
            format!("{app} doesn't resolve. Point *.{host} at this box in your DNS."),
        )
    } else {
        good("names", format!("Names below {host} resolve."))
    }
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
    use super::*;

    #[test]
    fn missing_kvm_is_explained_by_what_the_processor_says() {
        assert!(no_kvm("flags : fpu vmx").contains("modprobe"));
        assert!(no_kvm("flags : fpu hypervisor").contains("nested"));
        assert!(no_kvm("flags : fpu").contains("BIOS"));
    }
    #[test]
    fn little_memory_is_told_apart_from_used_memory() {
        let meminfo = |total: u64, free: u64| {
            memory(&format!(
                "MemTotal: {} kB\nMemAvailable: {} kB\n",
                total * 1024,
                free * 1024
            ))
            .state
        };
        assert_eq!(meminfo(1000, 900), State::Fail);
        assert_eq!(meminfo(8000, 200), State::Warn);
        assert_eq!(meminfo(8000, 4000), State::Ok);
    }
    #[test]
    fn addresses_are_read_as_a_browser_would() {
        assert_eq!(host_port("http://localhost:7474"), ("localhost", 7474));
        assert_eq!(
            host_port("https://home.example.org"),
            ("home.example.org", 443)
        );
        assert_eq!(host_port("http://[::1]"), ("[::1]", 80));
        assert_eq!(
            here("0.0.0.0:80".parse().unwrap()).to_string(),
            "127.0.0.1:80"
        );
    }
    #[test]
    fn an_old_kernel_is_refused() {
        assert_eq!(kernel("5.10.0-28-amd64\n").state, State::Fail);
        assert_eq!(kernel("6.8.0-49-generic\n").state, State::Ok);
    }
}
