//! One service, from its image to its program. This runs as the first process of the service's own
//! namespaces, and ends by becoming the program.
use crate::{
    root::{self, Root},
    sys::{During, check, mount, text, unmount},
    user,
};
use std::{
    collections::BTreeMap,
    ffi::CString,
    fs, io,
    os::unix::fs::{PermissionsExt, chown, symlink},
    path::Path,
};
use trine_core::vm::{Guest, Service};

const PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
/// What container images expect root to be able to do. Making devices is left out: with that, a
/// service could write to the console and pretend to be another.
const CAPABILITIES: [u32; 12] = [
    0,  // CHOWN
    1,  // DAC_OVERRIDE
    3,  // FOWNER
    4,  // FSETID
    5,  // KILL
    6,  // SETGID
    7,  // SETUID
    8,  // SETPCAP
    10, // NET_BIND_SERVICE
    13, // NET_RAW
    18, // SYS_CHROOT
    31, // SETFCAP
];

/// Where a kept folder is on the disk. The names stay readable and no two folders share one.
fn kept(service: &str, folder: &str) -> String {
    let name = folder[1..].replace('%', "\u{1}").replace('/', "%");
    format!("/disk/data/{service}/{name}")
}
fn device(root: &Path, name: &str, major: u32, minor: u32) -> io::Result<()> {
    let path = root.join(name);
    let made = unsafe {
        libc::mknod(
            text(&path)?.as_ptr(),
            libc::S_IFCHR | 0o666,
            libc::makedev(major, minor),
        )
    };
    check(made).during(format_args!("/dev/{name}"))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o666))
}
fn devices(root: &Root) -> io::Result<()> {
    let quiet = libc::MS_NOSUID | libc::MS_NOEXEC;
    mount(
        "dev",
        root::path(&root.folder("/dev")?),
        "tmpfs",
        quiet,
        "mode=755,size=1m",
    )?;
    let dev = root::path(&root.folder("/dev")?).read_link()?;
    for (name, major, minor) in [
        ("null", 1, 3),
        ("zero", 1, 5),
        ("full", 1, 7),
        ("random", 1, 8),
        ("urandom", 1, 9),
        ("tty", 5, 0),
    ] {
        device(&dev, name, major, minor)?;
    }
    for (name, to) in [
        ("fd", "/proc/self/fd"),
        ("stdin", "/proc/self/fd/0"),
        ("stdout", "/proc/self/fd/1"),
        ("stderr", "/proc/self/fd/2"),
        ("ptmx", "pts/ptmx"),
    ] {
        symlink(to, dev.join(name))?;
    }
    for (name, kind, options) in [
        ("pts", "devpts", "newinstance,ptmxmode=0666,mode=620,gid=5"),
        ("shm", "tmpfs", "mode=1777"),
        ("mqueue", "mqueue", ""),
    ] {
        fs::create_dir(dev.join(name))?;
        mount(kind, dev.join(name), kind, quiet | libc::MS_NODEV, options)?;
    }
    Ok(())
}
/// The kernel's own folders. A service can look at the settings but not change them.
fn kernel(root: &Root) -> io::Result<()> {
    let flags = libc::MS_NOSUID | libc::MS_NOEXEC | libc::MS_NODEV;
    mount(
        "proc",
        root::path(&root.folder("/proc")?),
        "proc",
        flags,
        "",
    )?;
    for at in ["/proc/sys", "/proc/sysrq-trigger", "/proc/irq", "/proc/bus"] {
        if let Ok(found) = root.find(at) {
            mount(
                root::path(&found),
                root::path(&found),
                "",
                libc::MS_BIND,
                "",
            )?;
            let bound = root.find(at)?;
            let again = libc::MS_REMOUNT | libc::MS_BIND | libc::MS_RDONLY | flags;
            mount("", root::path(&bound), "", again, "")?;
        }
    }
    mount(
        "sysfs",
        root::path(&root.folder("/sys")?),
        "sysfs",
        flags | libc::MS_RDONLY,
        "",
    )
}
fn data(root: &Root, service: &Service, owner: (u32, u32)) -> io::Result<()> {
    for folder in &service.data {
        let disk = kept(&service.name, folder);
        if !Path::new(&disk).exists() {
            let part = format!("{disk}.part");
            remove(part.as_ref())?;
            fs::create_dir_all(format!("/disk/data/{}", service.name))?;
            match root.find(folder) {
                Ok(found) => root::copy(&root::path(&found), part.as_ref())
                    .during(format_args!("copying what the image has in {folder}"))?,
                // The image doesn't say whose it is, so the service gets it.
                Err(_) => {
                    fs::create_dir(&part)?;
                    chown(&part, Some(owner.0), Some(owner.1))?;
                }
            }
            fs::rename(part, &disk)?;
        }
        mount(
            &disk,
            root::path(&root.folder(folder)?),
            "",
            libc::MS_BIND,
            "",
        )?;
    }
    Ok(())
}
/// Where the guest has a folder that the app shares with others.
pub fn shared(index: usize) -> String {
    format!("/folders/{index}")
}
fn folders(root: &Root, service: &Service) -> io::Result<()> {
    for (at, folder) in &service.folders {
        let to = root.folder(at)?;
        mount(
            shared(folder.folder),
            root::path(&to),
            "",
            libc::MS_BIND,
            "",
        )?;
    }
    Ok(())
}
fn names(guest: &Guest) -> String {
    let services: Vec<&str> = guest.services.iter().map(|s| s.name.as_str()).collect();
    let (services, me) = (services.join(" "), &guest.hostname);
    format!(
        "127.0.0.1 localhost\n::1 localhost ip6-localhost ip6-loopback\n127.0.0.1 {services} {me}\n"
    )
}
/// Tries each folder in the service's own PATH, as a shell would.
fn become_program(argv: &[String], env: &BTreeMap<String, String>) -> io::Error {
    let run = || -> io::Result<()> {
        let program = argv.first().ok_or_else(|| {
            io::Error::other("neither the image nor the app file says what to run")
        })?;
        let args = argv.iter().map(text).collect::<io::Result<Vec<_>>>()?;
        let env = env
            .iter()
            .map(|(k, v)| text(format!("{k}={v}")))
            .collect::<io::Result<Vec<_>>>()?;
        let list = |all: &[CString]| {
            let ends = std::iter::once(std::ptr::null());
            all.iter()
                .map(|s| s.as_ptr())
                .chain(ends)
                .collect::<Vec<_>>()
        };
        let (args_list, env_list) = (list(&args), list(&env));
        let path = env_path(&env);
        let mut worst = io::Error::from(io::ErrorKind::NotFound);
        let folders = if program.contains('/') { "" } else { &path };
        for folder in folders.split(':') {
            let file = if program.contains('/') {
                program.clone()
            } else {
                format!("{}/{program}", if folder.is_empty() { "." } else { folder })
            };
            unsafe { libc::execve(text(&file)?.as_ptr(), args_list.as_ptr(), env_list.as_ptr()) };
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::NotFound {
                worst = error;
            }
        }
        Err(worst).during(format_args!("starting {program}"))
    };
    run().expect_err("a program that starts takes this one's place")
}
fn env_path(env: &[CString]) -> String {
    env.iter()
        .find_map(|e| e.to_str().ok()?.strip_prefix("PATH="))
        .unwrap_or(PATH)
        .into()
}

/// Everything services write outside their data folders is in here.
const SCRATCH: &str = "/disk/scratch";

/// Removes what services wrote, for all of them.
pub fn clear() -> io::Result<()> {
    remove(SCRATCH.as_ref()).during("clearing what services wrote")
}
fn remove(folder: &Path) -> io::Result<()> {
    match fs::remove_dir_all(folder) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}
/// Only returns when something went wrong.
pub fn run(guest: &Guest, service: &Service) -> io::Result<()> {
    mount("", "/", "", libc::MS_REC | libc::MS_PRIVATE, "")?;
    // Each start gets a fresh writable layer. That it is lost anyway makes `volatile` safe.
    let scratch = format!("{SCRATCH}/{}", service.name);
    remove(scratch.as_ref())?;
    for part in ["upper", "work"] {
        fs::create_dir_all(format!("{scratch}/{part}"))?;
    }
    let options = format!(
        "lowerdir=/images/{},upperdir={scratch}/upper,workdir={scratch}/work,volatile",
        service.image
    );
    mount("overlay", "/root", "overlay", libc::MS_NODEV, &options)?;
    let root = Root::new("/root")?;
    let user = user::find(
        &service.user,
        &root.read("/etc/passwd").unwrap_or_default(),
        &root.read("/etc/group").unwrap_or_default(),
    )?;
    let owner = (user.uid, user.gid);

    kernel(&root)?;
    devices(&root)?;
    data(&root, service, owner)?;
    folders(&root, service)?;
    if root.find("/tmp").is_err() {
        let tmp = root.folder("/tmp")?;
        fs::set_permissions(root::path(&tmp), fs::Permissions::from_mode(0o1777))
            .during("making /tmp")?;
    }
    let hostname = format!("{}\n", guest.hostname);
    let resolver = "nameserver 127.0.0.1\noptions ndots:0\n";
    for (at, content) in [
        ("/etc/hosts", names(guest).as_str()),
        ("/etc/hostname", &hostname),
        ("/etc/resolv.conf", resolver),
    ] {
        root.write(at, content, (0, 0))?;
    }
    for file in guest.files.iter().filter(|f| f.service == service.name) {
        root.write(&file.path, &file.text, owner)?;
    }
    let cwd = if service.cwd.is_empty() {
        "/"
    } else {
        &service.cwd
    };
    root.folder(cwd)?;
    drop(root);

    std::env::set_current_dir("/root")?;
    // The old root ends up under the new one, and is then let go.
    check(unsafe { libc::syscall(libc::SYS_pivot_root, c".".as_ptr(), c".".as_ptr()) as i32 })
        .during("entering the image")?;
    unmount(".", libc::MNT_DETACH)?;
    std::env::set_current_dir("/")?;

    let mut env = service.env.clone();
    for (name, value) in [
        ("HOME", &user.home),
        ("HOSTNAME", &guest.hostname),
        ("PATH", &PATH.into()),
    ] {
        env.entry(name.into()).or_insert(value.clone());
    }
    unsafe {
        for capability in (0..64).filter(|c| !CAPABILITIES.contains(c)) {
            libc::prctl(libc::PR_CAPBSET_DROP, capability, 0, 0, 0);
        }
        let files = libc::rlimit {
            rlim_cur: 65536,
            rlim_max: 65536,
        };
        check(libc::setrlimit(libc::RLIMIT_NOFILE, &files))?;
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
        libc::umask(0o022);
        libc::setsid();
        check(libc::setgroups(user.groups.len(), user.groups.as_ptr()))?;
        check(libc::setgid(user.gid))?;
        check(libc::setuid(user.uid))?;
    }
    std::env::set_current_dir(cwd).during(format_args!("entering {cwd}"))?;
    Err(become_program(&service.argv, &env))
}
