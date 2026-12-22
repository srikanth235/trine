//! Runs one app's microVM. It only does what its [`Machine`] says, inside the systemd unit's sandbox.
use krun::{
    BlockDevice, ConsoleDevice, DeviceManager, DiskFormat, KernelFormat, MmioDeviceManager,
    Payload, RngDevice, TsiFlags, VmmBuilder, VsockDevice,
};
use std::{
    env, fs,
    io::{self, Write},
    os::{fd::AsFd, unix::net::UnixListener},
    path::{Path, PathBuf},
    thread,
};
use trine_core::vm::{CONFIG_PORT, CONTROL_PORT, DIAL_PORT, Machine, STREAM_BASE};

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
fn main() -> Result {
    env_logger::init();
    let machine = machine()?;
    let dir = PathBuf::from(env::var("RUNTIME_DIRECTORY")?);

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

    let (stdin, stdout, stderr) = (io::stdin(), io::stdout(), io::stderr());
    let mut devices = MmioDeviceManager::new();
    let mut console = ConsoleDevice::builder();
    console.add_default_console(
        Some(stdin.as_fd()),
        Some(stdout.as_fd()),
        Some(stderr.as_fd()),
    )?;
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
    devices.add(RngDevice::new()?);

    let mut vsock = VsockDevice::new(3, TsiFlags::empty())?;
    vsock.add_unix_port(CONFIG_PORT, &config, false);
    if let Some(dial) = &machine.dial {
        vsock.add_unix_port(DIAL_PORT, Path::new(dial), false);
    }
    let publish = machine.publish.iter().map(|port| {
        (
            STREAM_BASE + u32::from(*port),
            dir.join(format!("port-{port}.sock")),
        )
    });
    for (port, path) in publish.chain([(CONTROL_PORT, dir.join("control.sock"))]) {
        fresh(&path)?;
        vsock.add_unix_port(port, &path, true);
    }
    vsock.set_proxy_limit(256);
    devices.add(vsock);

    // Shows the kernel's own messages from its first line.
    let debug = env::var_os("TRINE_DEBUG").is_some();
    let payload = Payload::load_external(
        Path::new(&machine.kernel),
        KernelFormat::Elf,
        Some(Path::new(&machine.initramfs)),
        if debug {
            "earlyprintk=ttyS0 console=ttyS0 console=hvc0 panic=-1 reboot=k no-kvmapf"
        } else {
            "console=hvc0 quiet panic=-1 reboot=k no-kvmapf"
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
