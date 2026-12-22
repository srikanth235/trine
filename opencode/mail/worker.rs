use krun::{
    BlockDevice, ConsoleDevice, DeviceManager, DiskFormat, KernelFormat, MmioDeviceManager,
    Payload, RngDevice, TsiFlags, VmmBuilder, VsockDevice,
};
use std::{
    env, fs, io,
    os::{fd::AsFd, unix::fs::PermissionsExt},
    path::{Path, PathBuf},
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = PathBuf::from(env::var("STATE_DIRECTORY")?);
    let sock = PathBuf::from(env::var("RUNTIME_DIRECTORY")?).join("http.sock");
    let data = dir.join("data.ext4");
    let lock = fs::File::create(dir.join("worker.lock"))?;
    lock.try_lock()?;
    if !data.try_exists()? {
        return Err("Missing private app disk".into());
    }
    fs::set_permissions(&data, fs::Permissions::from_mode(0o600))?;
    if sock.try_exists()? {
        fs::remove_file(&sock)?;
    }
    let stdin = io::stdin();
    let stdout = io::stdout();
    let stderr = io::stderr();
    let mut dev = MmioDeviceManager::new();
    let mut console = ConsoleDevice::builder();
    console.add_default_console(
        Some(stdin.as_fd()),
        Some(stdout.as_fd()),
        Some(stderr.as_fd()),
    )?;
    dev.add(console.build()?);
    let mut root = BlockDevice::new("root", Path::new("root.ext4"), DiskFormat::Raw)?;
    root.set_read_only(true);
    dev.add(root);
    dev.add(BlockDevice::new("data", &data, DiskFormat::Raw)?);
    if dir == Path::new("/var/lib/trine-vm-4")
        && let Some(creds) = env::var_os("CREDENTIALS_DIRECTORY")
    {
        let mut seed = BlockDevice::new(
            "bootstrap",
            &PathBuf::from(creds).join("bootstrap"),
            DiskFormat::Raw,
        )?;
        seed.set_read_only(true);
        dev.add(seed);
    }
    dev.add(RngDevice::new()?);
    let mut vsock = VsockDevice::new(3, TsiFlags::empty())?;
    vsock.add_unix_port(8080, &sock, true);
    let forge = fs::read_to_string("profile")?.trim() == "forgejo";
    let runtime = sock.parent().unwrap();
    vsock.add_unix_port(8081, &runtime.join("app.sock"), true);
    if forge && dir == Path::new("/var/lib/trine-vm-3") {
        vsock.add_unix_port(8590, Path::new("/run/trine-mail.sock"), false);
    }
    if !forge {
        vsock.add_unix_port(8082, &runtime.join("imap.sock"), true);
        vsock.add_unix_port(8083, &runtime.join("submit.sock"), true);
    }
    let managed = matches!(
        sock.to_str(),
        Some("/run/trine-vm-3/http.sock" | "/run/trine-vm-4/http.sock")
    );
    if managed {
        vsock.add_unix_port(8592, Path::new("/run/trine-environment.sock"), false);
    }
    vsock.set_proxy_limit(48);
    vsock.set_send_queue_budget(1048576);
    dev.add(vsock);
    let args = if managed {
        "console=hvc0 dummy.numdummies=0 root=/dev/vda rootfstype=ext4 ro rootwait init=/init panic=-1 loglevel=4 trine.env=1"
    } else {
        "console=hvc0 dummy.numdummies=0 root=/dev/vda rootfstype=ext4 ro rootwait init=/init panic=-1 loglevel=4"
    };
    let payload = Payload::load_external(Path::new("Image"), KernelFormat::Raw, None, args)?;
    let mut vm = VmmBuilder::new();
    vm.vcpus(1)?
        .ram_mib(if forge { 384 } else { 512 })?
        .payload(payload)
        .devices(dev);
    vm.build()?.run_and_exit().map(|_| ()).map_err(Into::into)
}
