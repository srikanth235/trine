//! The first program in every Trine VM.
mod keep;
mod names;
mod output;
mod root;
mod service;
mod steer;
mod sys;
mod user;

use keep::Keeper;
use std::{
    collections::BTreeMap,
    env, fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpStream},
    os::unix::net::UnixStream,
    time::Duration,
};
use sys::{During, mount};
use trine_core::{
    inside::Home,
    relay,
    vm::{
        Answer, Ask, CONFIG_PORT, CONTROL_PORT, DIAL_PORT, Guest, HOME_BASE, HOME_UDP_BASE,
        STREAM_BASE, Vitals, WEB_PORT, tag,
    },
};

/// Only this program can see it. Services have a root of their own.
const SETTINGS: &str = "/guest.json";

/// `/dev/vda` is the first image. The app's disk comes after the last.
fn disk(index: usize) -> String {
    format!("/dev/vd{}", char::from(b'a' + index as u8))
}
fn boot() -> io::Result<Guest> {
    fs::create_dir_all("/dev")?;
    mount("devtmpfs", "/dev", "devtmpfs", 0, "")?;
    sys::console()?;
    fs::create_dir_all("/proc")?;
    mount("proc", "/proc", "proc", 0, "")?;
    sys::leave_initramfs()?;

    let mut text = String::new();
    sys::host(CONFIG_PORT)?.read_to_string(&mut text)?;
    let guest: Guest = serde_json::from_str(&text)
        .map_err(io::Error::from)
        .during("the settings from the host")?;
    fs::write(SETTINGS, text)?;

    let images = guest
        .services
        .iter()
        .map(|s| s.image + 1)
        .max()
        .unwrap_or(0);
    for index in 0..images {
        let at = format!("/images/{index}");
        fs::create_dir(&at)?;
        mount(
            disk(index),
            at,
            "squashfs",
            libc::MS_RDONLY | libc::MS_NODEV,
            "",
        )?;
    }
    // Freed space goes back to the host with `discard`, which keeps copies small.
    let options = "discard,errors=remount-ro";
    mount(
        disk(images),
        "/disk",
        "ext4",
        libc::MS_NODEV | libc::MS_NOATIME,
        options,
    )?;
    service::clear()?;
    let shared = guest.services.iter().flat_map(|s| s.folders.values());
    let shared: BTreeMap<usize, bool> = shared.map(|m| (m.folder, m.write)).collect();
    for (index, write) in shared {
        let at = service::shared(index);
        fs::create_dir_all(&at)?;
        let only = if write { 0 } else { libc::MS_RDONLY };
        let safe = libc::MS_NOSUID | libc::MS_NODEV;
        mount(tag(index), at, "virtiofs", safe | only, "")?;
    }

    fs::write("/proc/sys/kernel/hostname", &guest.hostname)?;
    // What container images are used to.
    fs::write("/proc/sys/net/ipv4/ip_unprivileged_port_start", "0")?;
    fs::write("/proc/sys/vm/max_map_count", "262144")?;
    let services = guest.services.iter().map(|s| s.name.clone()).collect();
    names::start(services, guest.reach.clone())?;
    home(&guest)?;
    Ok(guest)
}
/// Devices at home that the app reaches, and those that call it.
fn home(guest: &Guest) -> io::Result<()> {
    let home = Home::new(|| sys::host(DIAL_PORT), names::complaints());
    home.reach(&guest.reach)?;
    for (port, udp) in Answer::insides(&guest.answers) {
        let home = home.clone();
        let base = if udp { HOME_UDP_BASE } else { HOME_BASE };
        sys::serve(base + u32::from(port), move |stream| {
            let _ = match udp {
                true => home.told(stream, port),
                false => home.called(stream, port),
            };
        })?;
    }
    Ok(())
}
fn publish(port: u32, to: u16) -> io::Result<()> {
    sys::serve(port, move |stream| {
        // Until the service listens, the connection closes at once.
        if let Ok(service) = TcpStream::connect((Ipv4Addr::LOCALHOST, to)) {
            let _ = service.set_nodelay(true);
            let _ = relay::run(stream, service, relay::IDLE);
        }
    })
}
fn vitals(keeper: &Keeper) -> io::Result<Vitals> {
    let memory = fs::read_to_string("/proc/meminfo")?;
    let kib = |name: &str| {
        let line = memory.lines().find_map(|l| l.strip_prefix(name));
        line.and_then(|l| l.split_whitespace().next()?.parse().ok())
            .unwrap_or(0)
    };
    let mut disk: libc::statvfs = unsafe { std::mem::zeroed() };
    sys::check(unsafe { libc::statvfs(c"/disk".as_ptr(), &mut disk) })?;
    let mib = |blocks: u64| (blocks * disk.f_frsize) >> 20;
    Ok(Vitals {
        services: keeper.vitals(),
        memory_total_kib: kib("MemTotal:"),
        memory_available_kib: kib("MemAvailable:"),
        disk_total_mib: mib(disk.f_blocks),
        disk_free_mib: mib(disk.f_bavail),
    })
}
fn power_off() -> ! {
    unsafe {
        libc::sync();
        libc::reboot(libc::RB_AUTOBOOT);
    }
    unreachable!()
}
fn stop(keeper: &Keeper) -> ! {
    keeper.stop();
    let clean = service::clear().and_then(|_| sys::unmount("/disk", 0));
    match clean {
        Ok(()) => println!("trine: stopped"),
        Err(e) => println!("trine: stopped, but {e}"),
    }
    power_off()
}
fn control(mut stream: UnixStream, keeper: &Keeper) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut line = String::new();
    BufReader::new(&stream).take(4096).read_line(&mut line)?;
    match serde_json::from_str(&line)? {
        Ask::Status { now } => {
            sys::set_clock(now);
            writeln!(stream, "{}", serde_json::to_string(&vitals(keeper)?)?)
        }
        Ask::Stop => {
            writeln!(stream, "{{}}")?;
            drop(stream);
            stop(keeper)
        }
    }
}
fn init() -> io::Result<()> {
    let guest = boot()?;
    println!("trine: started {}", guest.hostname);
    let keeper = Keeper::new(guest.services.clone());
    let one = keeper.clone();
    sys::serve(CONTROL_PORT, move |stream| {
        if let Err(e) = control(stream, &one) {
            println!("trine: a question from the host failed: {e}");
        }
    })?;
    if let Some(port) = guest.web {
        publish(WEB_PORT, port)?;
    }
    for port in guest.publish {
        publish(STREAM_BASE + u32::from(port), port)?;
    }
    keeper.start();
    loop {
        std::thread::park();
    }
}
/// `init service <index>`: what [`Keeper`] starts.
fn service(index: usize) -> io::Result<()> {
    let guest: Guest = serde_json::from_str(&fs::read_to_string(SETTINGS)?)?;
    service::run(&guest, &guest.services[index])
}
fn main() {
    let args: Vec<String> = env::args().collect();
    let result = match args.get(1).map(String::as_str) {
        Some("service") => service(args[2].parse().expect("an index")),
        _ => init(),
    };
    if let Err(e) = result {
        println!("trine: {e}");
        if std::process::id() == 1 && args.len() == 1 {
            power_off();
        }
        std::process::exit(127);
    }
}
