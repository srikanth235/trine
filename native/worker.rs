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
        let tmp = dir.join("initial.tmp");
        fs::copy("blank.ext4", &tmp)?;
        fs::File::open(&tmp)?.sync_all()?;
        fs::rename(tmp, &data)?;
        fs::File::open(&dir)?.sync_all()?;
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
    dev.add(RngDevice::new()?);
    let mut vsock = VsockDevice::new(3, TsiFlags::empty())?;
    vsock.add_unix_port(8080, &sock, true);
    vsock.set_proxy_limit(24);
    vsock.set_send_queue_budget(1048576);
    dev.add(vsock);
    let payload = Payload::load_external(
        Path::new("Image"),
        KernelFormat::Raw,
        None,
        "console=hvc0 dummy.numdummies=0 root=/dev/vda rootfstype=ext4 ro rootwait init=/init panic=-1 loglevel=4",
    )?;
    let mut vm = VmmBuilder::new();
    vm.vcpus(1)?.ram_mib(128)?.payload(payload).devices(dev);
    vm.build()?.run_and_exit().map(|_| ()).map_err(Into::into)
}
