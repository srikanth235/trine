//! Runs one app's microVM. It only does what its [`Machine`] says, inside the systemd unit's sandbox.
//!
//!     trine-runner [MACHINE]   run until the guest powers off
//!     trine-runner stop        ask the guest to stop its services and wait until it has
use krun::{
    BlockDevice, ConsoleDevice, DeviceManager, DiskFormat, FsDevice, KernelFormat,
    MmioDeviceManager, Payload, PermissionSemantics, RngDevice, TermSize, TsiFlags, VmmBuilder,
    VsockDevice,
};
use std::{
    env, fs,
    io::{self, Write},
    os::{
        fd::AsFd,
        unix::net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    thread,
    time::Duration,
};
use trine_core::vm::{
    Answer, Ask, CONFIG_PORT, CONTROL_PORT, CONTROL_SOCKET, DIAL_PORT, HOME_BASE, HOME_UDP_BASE,
    Machine, STREAM_BASE, WEB_PORT, WEB_SOCKET, home_socket, shared_socket, tag,
};

/// How this kind of computer starts Linux: the file `kernel/build.sh` makes, how it is told of the
/// serial port, and what else it needs to hear.
#[cfg(target_arch = "x86_64")]
const KERNEL: KernelFormat = KernelFormat::Elf;
#[cfg(target_arch = "x86_64")]
const SERIAL: &str = "earlyprintk=ttyS0 console=ttyS0";
#[cfg(target_arch = "x86_64")]
const OPTIONS: &str = "panic=-1 reboot=k no-kvmapf";
#[cfg(target_arch = "aarch64")]
const KERNEL: KernelFormat = KernelFormat::Raw;
#[cfg(target_arch = "aarch64")]
const SERIAL: &str = "earlycon console=ttyAMA0";
#[cfg(target_arch = "aarch64")]
const OPTIONS: &str = "panic=-1";

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

/// A systemd credential, or a path for tests.
fn machine() -> Result<Machine> {
    let path = match env::args_os().nth(1) {
        Some(path) => PathBuf::from(path),
        None => PathBuf::from(env::var("CREDENTIALS_DIRECTORY")?).join("machine"),
    };
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}
fn fresh(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}
/// systemd runs this before it ends the unit, so it also happens when the host shuts down.
fn stop(dir: &Path) -> Result {
    // Without it, the VM has ended by itself.
    let Ok(main) = env::var("MAINPID") else {
        return Ok(());
    };
    // A guest that is gone, or that never got this far, is systemd's to end.
    let mut guest = UnixStream::connect(dir.join(CONTROL_SOCKET))?;
    writeln!(guest, "{}", serde_json::to_string(&Ask::Stop)?)?;
    while Path::new("/proc").join(&main).exists() {
        thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}
fn main() -> Result {
    env_logger::init();
    let dir = PathBuf::from(env::var("RUNTIME_DIRECTORY")?);
    if env::args().nth(1).as_deref() == Some("stop") {
        return stop(&dir);
    }
    let machine = machine()?;

    let config = dir.join("config.sock");
    fresh(&config)?;
    let listener = UnixListener::bind(&config)?;
    let settings = serde_json::to_vec(&machine.guest)?;
    thread::spawn(move || {
        for guest in listener.incoming().flatten() {
            if let Err(e) = (&guest).write_all(&settings) {
                eprintln!("The guest did not take its settings: {e}");
            }
        }
    });

    let stdout = io::stdout();
    let mut devices = MmioDeviceManager::new();
    let mut console = ConsoleDevice::builder();
    // With a size, it is the guest's `/dev/hvc0`. Without an input, nothing can type into it.
    let size = TermSize { cols: 0, rows: 0 };
    console.add_inout_port("console", None, Some(stdout.as_fd()), Some(&size))?;
    devices.add(console.build()?);
    for (i, image) in machine.images.iter().enumerate() {
        let mut disk = BlockDevice::new(&format!("image{i}"), Path::new(image), DiskFormat::Raw)?;
        disk.set_read_only(true);
        devices.add(disk);
    }
    devices.add(BlockDevice::new(
        "disk",
        Path::new(&machine.disk),
        DiskFormat::Raw,
    )?);
    for (index, folder) in machine.folders.iter().enumerate() {
        let (name, at) = (tag(index), Path::new(&folder.path));
        let mut share = match folder.write {
            true => FsDevice::new(&name, at)?,
            false => FsDevice::new_read_only(&name, at)?,
        };
        // Services have users that mean nothing out here. On the host all is done by this one.
        share.set_permission_semantics(PermissionSemantics::LinuxSimplifiedFixedOwner)?;
        share.set_fixed_owner(0, 0)?;
        // Other apps change what is in there. It also keeps the guest from remembering every file
        // it has ever seen, because each of those is held open here.
        share.set_cache_timeouts(0, 0)?;
        devices.add(share);
    }
    devices.add(RngDevice::new()?);

    let mut vsock = VsockDevice::new(3, TsiFlags::empty())?;
    vsock.add_unix_port(CONFIG_PORT, &config, false);
    if let Some(dial) = &machine.dial {
        vsock.add_unix_port(DIAL_PORT, Path::new(dial), false);
    }
    let mut listen = vec![(CONTROL_PORT, CONTROL_SOCKET.to_string())];
    if machine.guest.web.is_some() {
        listen.push((WEB_PORT, WEB_SOCKET.into()));
    }
    for port in &machine.guest.publish {
        listen.push((STREAM_BASE + u32::from(*port), shared_socket(*port)));
    }
    for (port, udp) in Answer::insides(&machine.guest.answers) {
        let base = if udp { HOME_UDP_BASE } else { HOME_BASE };
        listen.push((base + u32::from(port), home_socket(port, udp)));
    }
    for (port, name) in listen {
        let path = dir.join(name);
        fresh(&path)?;
        vsock.add_unix_port(port, &path, true);
    }
    // The app may have as many connections to others as devices at home have to it.
    vsock.set_proxy_limit(512);
    devices.add(vsock);

    // Shows the kernel's own messages from its first line.
    let debug = env::var_os("TRINE_DEBUG").is_some();
    let payload = Payload::load_external(
        Path::new(&machine.kernel),
        KERNEL,
        Some(Path::new(&machine.initramfs)),
        &if debug {
            format!("{SERIAL} console=hvc0 {OPTIONS}")
        } else {
            format!("console=hvc0 quiet {OPTIONS}")
        },
    )?;
    let mut vm = VmmBuilder::new();
    if debug {
        vm.add_serial_console(None, Some(stdout.as_fd()))?;
    }
    vm.vcpus(machine.cpus)?
        .ram_mib(machine.memory_mib)?
        .payload(payload)
        .devices(devices);
    vm.build()?.run_and_exit().map(|_| ()).map_err(Into::into)
}
