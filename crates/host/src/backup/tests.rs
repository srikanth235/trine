//! Against the real restic, which has to be installed.
use super::*;
use std::{
    collections::BTreeMap,
    io::{Seek, SeekFrom},
    os::unix::fs::PermissionsExt,
    sync::atomic::{AtomicU32, Ordering},
};

struct Folder(PathBuf);
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Folder {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("trine-restic-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn repository(&self) -> Repository {
        Repository {
            to: self.0.join("repo").to_str().unwrap().into(),
            password: "abcd-efgh-ijkm".into(),
            env: BTreeMap::new(),
        }
    }
    /// A disk of 8 MiB, mostly holes.
    fn disk(&self, name: &str, says: &[u8]) -> PathBuf {
        self.disk_of(8 << 20, name, says)
    }
    fn disk_of(&self, bytes: u64, name: &str, says: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        let mut file = fs::File::create(&path).unwrap();
        file.set_len(bytes).unwrap();
        file.seek(SeekFrom::Start(3 << 20)).unwrap();
        file.write_all(says).unwrap();
        path
    }
}
fn save(restic: &Restic, app: Option<&str>, disk: Option<&Path>, record: &str) -> String {
    let kept = disk.map(Kept::Disk);
    restic.save(app, 1000, kept, record, &|_| {}).unwrap()
}
fn packs(repo: &str) -> Vec<PathBuf> {
    let mut all = vec![];
    for folder in fs::read_dir(Path::new(repo).join("data")).unwrap() {
        for file in fs::read_dir(folder.unwrap().path()).unwrap() {
            all.push(file.unwrap().path());
        }
    }
    all
}

#[test]
fn a_disk_and_its_record_come_back_as_they_were() {
    let folder = Folder::new();
    let to = folder.repository();
    let restic = Restic {
        to: &to,
        work: &folder.0.join("work"),
        gentle: true,
    };
    restic.open(None).unwrap();
    // Opening it again doesn't replace it.
    restic.open(None).unwrap();
    // macOS writes out the holes of a small file.
    let disk = folder.disk_of(256 << 20, "disk", b"hello");
    let id = save(&restic, Some("notes"), Some(&disk), "{\"a\":1}");
    save(&restic, None, None, "the box");

    let mut found = restic.list().unwrap();
    found.sort_by(|a, b| a.app.cmp(&b.app));
    assert_eq!(found[0].app, None);
    assert_eq!(found[1].app.as_deref(), Some("notes"));
    assert_eq!((found[1].at, &found[1].id), (1000, &id));
    assert_eq!(restic.record(&id).unwrap(), "{\"a\":1}");
    // Bringing it back takes room for what is in it.
    let mut kept = restic.found(&id).unwrap();
    let needs = takes_mib(&kept, 256 << 20);
    assert!(needs < 64, "{kept}: {needs}");
    assert_eq!(takes_mib(&kept, 0), 0);
    kept["tags"] = serde_json::json!(["trine"]);
    assert_eq!(takes_mib(&kept, 256 << 20), 256);

    let back = folder.0.join("back");
    fs::write(&back, b"keep").unwrap();
    let why = restic.fetch(&id, &back, 8).unwrap_err();
    assert!(why.contains("restore limit"), "{why}");
    assert_eq!(fs::read(&back).unwrap(), b"keep");
    assert!(!back.with_extension("part").exists());
    restic.fetch(&id, &back, 256).unwrap();
    assert!(fs::read(&back).unwrap() == fs::read(&disk).unwrap());
    let takes = |path: &Path| fs::metadata(path).unwrap().blocks() * 512;
    assert!(
        takes(&back) < 64 << 20,
        "holes stay holes: {} bytes became {}",
        takes(&disk),
        takes(&back)
    );
    restic.check().unwrap();
}

#[test]
fn only_what_is_missing_in_a_shared_folder_comes_back() {
    use std::os::unix::fs::symlink;
    let folder = Folder::new();
    let to = folder.repository();
    let restic = Restic {
        to: &to,
        work: &folder.0.join("work"),
        gentle: true,
    };
    restic.open(None).unwrap();
    let files = folder.0.join("folders/photos/data/files");
    let write = |path: &str, text: &str| {
        let path = files.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    for path in ["2024/a*b.jpg", "2024/aXb.jpg", "2025/sea/c.jpg", "d.jpg"] {
        write(path, path);
    }
    fs::set_permissions(
        files.join("2025/sea/c.jpg"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let kept = Some(Kept::Folder(&files, 1));
    let name = Some("folder:photos");
    let id = restic.save(name, 1000, kept, "{}", &|_| {}).unwrap();
    assert_eq!(restic.list().unwrap()[0].app.as_deref(), name);
    assert_eq!(restic.record(&id).unwrap(), "{}");
    let back = |part: &str| crate::fill_folder(&files, |to| restic.fetch_folder(&id, part, to));
    let read = |path: &str| fs::read_to_string(files.join(path)).unwrap_or_default();

    assert!(!back("").unwrap(), "nothing is missing");
    // One folder is gone, another lost a file, and one file was changed since.
    fs::remove_dir_all(files.join("2024")).unwrap();
    fs::remove_file(files.join("2025/sea/c.jpg")).unwrap();
    write("2025/sea/new.jpg", "new");
    write("d.jpg", "changed");
    assert!(back("2024/a*b.jpg").unwrap());
    assert_eq!(read("2024/a*b.jpg"), "2024/a*b.jpg");
    assert_eq!(read("2024/aXb.jpg"), "");
    assert!(back("/2025/").unwrap());
    assert_eq!(read("2025/sea/c.jpg"), "2025/sea/c.jpg");
    let mode = files.join("2025/sea/c.jpg").metadata().unwrap().mode();
    assert_eq!(mode & 0o777, 0o666);
    assert!(back("").unwrap());
    assert_eq!(read("2024/aXb.jpg"), "2024/aXb.jpg");
    assert_eq!(
        (read("d.jpg"), read("2025/sea/new.jpg")),
        ("changed".into(), "new".into())
    );
    let why = back("2023").unwrap_err();
    assert!(why.contains("nothing called \"2023\""), "{why}");

    // An app put a link to somewhere else in the place of a folder.
    fs::remove_dir_all(files.join("2024")).unwrap();
    let elsewhere = folder.0.join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    symlink(&elsewhere, files.join("2024")).unwrap();
    assert!(!back("").unwrap());
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
    let beside = fs::read_dir(files.parent().unwrap()).unwrap();
    assert_eq!(beside.count(), 1, "what was fetched is cleared away");
}

#[test]
fn the_last_space_is_kept_for_other_apps_and_for_the_disk_itself() {
    let protected = REPOSITORY_RESERVE_MIB + WORK_MIB;
    assert!(allowance(0, true).is_err());
    assert!(allowance(protected, false).is_err());
    assert_eq!(allowance(protected + 100, true).unwrap(), 75);
    assert_eq!(allowance(protected + 4096, true).unwrap(), 4096 - 256);
    assert_eq!(allowance(protected + 100, false).unwrap(), 100);
    let dir = Folder::new();
    let why = check_reserves(&[(dir.0.clone(), u64::MAX)]).unwrap_err();
    assert!(why.contains("reserved disk space"), "{why}");
}

#[test]
fn space_never_echoes_an_address_or_guesses_a_remote_quota() {
    let folder = Folder::new();
    let remote = "sftp://private@example.test/private";
    let status = space(remote, &folder.0);
    assert_eq!(status["kind"], "remote");
    assert!(status["repository_free_mib"].is_null());
    assert!(status["app_write_limit_mib"].is_null());
    assert!(status["ready"].is_null());
    assert!(!status.to_string().contains("private"));
    let path = folder.0.join("private");
    let local = path.to_str().unwrap();
    let status = space(local, &folder.0);
    assert_eq!(status["kind"], "local");
    assert_eq!(status["ready"], false);
    assert!(!status.to_string().contains("private"));
    assert!(before_copy(local, &folder.0, "notes", None).is_err());
    assert!(before_copy(remote, &folder.0, "notes", Some(u64::MAX)).is_err());
    before_copy(remote, &folder.0, "notes", None).unwrap();
}

#[test]
fn only_new_packed_data_counts_when_the_repository_is_tight() {
    let folder = Folder::new();
    let to = folder.repository();
    let restic = Restic {
        to: &to,
        work: &folder.0.join("work"),
        gentle: false,
    };
    let stale = restic.folder("stage").unwrap().join("old");
    fs::write(&stale, b"left behind").unwrap();
    restic.open(None).unwrap();
    assert!(!stale.exists());
    // Give the dry run 1 MiB of room without filling the test machine.
    let free = REPOSITORY_RESERVE_MIB + WORK_MIB + 1;
    let disk = folder.disk("disk", b"a stub in a sparse disk");
    let args = ["backup", "--json", disk.to_str().unwrap()];
    restic.admit_save(&args, 8 * MIB, free, true).unwrap();
    let mut random = vec![0u8; 3 << 20];
    fs::File::open("/dev/urandom")
        .unwrap()
        .read_exact(&mut random)
        .unwrap();
    fs::write(&disk, &random).unwrap();
    let error = restic.admit_save(&args, 3 * MIB, free, true).unwrap_err();
    assert!(error.contains("Only 1 MiB"), "{error}");
    assert!(packs(&to.to).is_empty(), "no partial upload");
    let snapshot = save(&restic, Some("notes"), Some(&disk), "{}");
    restic.admit_save(&args, 3 * MIB, free, true).unwrap();
    assert_eq!(restic.list().unwrap()[0].id, snapshot);
    assert!(!restic.work.join("cache").exists());
    assert_eq!(fs::read_dir(restic.work.join("tmp")).unwrap().count(), 0);
}

#[test]
fn a_repository_inside_the_work_area_is_refused_before_cleanup() {
    let folder = Folder::new();
    let work = folder.0.join("work");
    let repo = work.join("tmp/repo");
    private(&repo).unwrap();
    fs::write(repo.join("config"), "keep").unwrap();
    let to = Repository {
        to: repo.to_str().unwrap().into(),
        ..folder.repository()
    };
    let restic = Restic {
        to: &to,
        work: &work,
        gentle: false,
    };
    assert!(restic.open(None).is_err());
    assert_eq!(fs::read(repo.join("config")).unwrap(), b"keep");
}

#[test]
fn a_local_sftp_subsystem_can_save_and_fetch_without_a_persistent_cache() {
    // Run OpenSSH's SFTP subsystem over pipes. No sshd, credentials or network.
    let server = "/usr/lib/openssh/sftp-server";
    if !Path::new(server).is_file() {
        return;
    }
    let folder = Folder::new();
    let mut to = folder.repository();
    to.to = format!("sftp:127.0.0.1:{}", to.to);
    let bin = folder.0.join("bin");
    private(&bin).unwrap();
    let executable = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|dir| dir.join("restic"))
        .find(|p| p.is_file())
        .unwrap();
    std::os::unix::fs::symlink(fs::canonicalize(executable).unwrap(), bin.join("restic")).unwrap();
    fs::write(bin.join("ssh"), format!("#!/bin/sh\nexec {server}\n")).unwrap();
    fs::set_permissions(bin.join("ssh"), fs::Permissions::from_mode(0o700)).unwrap();
    to.env.insert("PATH".into(), bin.to_str().unwrap().into());
    let restic = Restic {
        to: &to,
        work: &folder.0.join("work"),
        gentle: false,
    };
    restic.open(Some(&folder.0)).unwrap();
    let disk = folder.disk("disk", b"via sftp");
    let id = save(&restic, Some("notes"), Some(&disk), "{}");
    let back = folder.0.join("back");
    restic.fetch(&id, &back, 8).unwrap();
    assert!(fs::read(&back).unwrap() == fs::read(&disk).unwrap());
    assert!(!restic.work.join("cache").exists());
}

#[test]
fn another_password_is_refused_and_the_repository_is_left_alone() {
    let folder = Folder::new();
    let to = folder.repository();
    let work = folder.0.join("work");
    Restic {
        to: &to,
        work: &work,
        gentle: true,
    }
    .open(None)
    .unwrap();
    let wrong = Repository {
        password: "something else".into(),
        ..to.clone()
    };
    let restic = Restic {
        to: &wrong,
        work: &work,
        gentle: true,
    };
    assert_eq!(
        restic.open(None).unwrap_err(),
        "The password doesn't open this backup."
    );
    assert_eq!(
        restic.list().unwrap_err(),
        "The password doesn't open this backup."
    );
    Restic {
        to: &to,
        work: &work,
        gentle: true,
    }
    .open(None)
    .unwrap();
}

#[test]
fn a_place_that_can_not_be_written_is_said() {
    let folder = Folder::new();
    fs::write(folder.0.join("file"), "").unwrap();
    let mut to = folder.repository();
    to.to = folder.0.join("file/repo").to_str().unwrap().into();
    let restic = Restic {
        to: &to,
        work: &folder.0.join("work"),
        gentle: true,
    };
    let error = restic.open(None).unwrap_err();
    assert!(
        error.starts_with("The backup place can't be used."),
        "{error}"
    );
}

#[test]
fn a_place_that_does_not_answer_is_said_soon() {
    let folder = Folder::new();
    let to = Repository {
        // Nothing listens there.
        to: "rest:http://box:a%20password@127.0.0.1:1/trine".into(),
        ..folder.repository()
    };
    let restic = Restic {
        to: &to,
        work: &folder.0.join("work"),
        gentle: true,
    };
    let began = Instant::now();
    let error = restic.open(None).unwrap_err();
    assert!(
        error.starts_with("The backup place can't be used. Check that it is there."),
        "{error}"
    );
    assert!(error.contains("connection refused"), "{error}");
    assert!(!error.contains("password"), "{error}");
    assert!(began.elapsed() < Duration::from_secs(15));
}

#[test]
fn a_folder_on_the_same_disk_as_the_apps_is_an_unplugged_disk() {
    let folder = Folder::new();
    let to = folder.0.join("mnt/usb/trine");
    let error = on_another_disk(to.to_str().unwrap(), &[&folder.0]).unwrap_err();
    assert!(error.contains("not to be plugged in"), "{error}");
    assert!(on_another_disk("local:/usr/x", &[Path::new("/")]).is_err());
    // /dev stands for a disk of its own.
    on_another_disk("/dev/x", &[&folder.0]).unwrap();
    on_another_disk("sftp:me@host:/backups", &[&folder.0]).unwrap();
}

#[test]
fn a_lock_left_by_a_killed_run_does_not_stop_the_next() {
    let folder = Folder::new();
    let to = folder.repository();
    let work = folder.0.join("work");
    let restic = Restic {
        to: &to,
        work: &work,
        gentle: true,
    };
    restic.open(None).unwrap();
    let locks = Path::new(&to.to).join("locks");
    // It has another name until it is whole.
    let is_lock = |name: &str| !name.contains("-tmp-");
    let held = || {
        let mut names = fs::read_dir(&locks).unwrap().flatten();
        names.any(|entry| is_lock(entry.file_name().to_str().unwrap()))
    };
    // A backup that reads from a pipe holds its lock until it is killed.
    let password = folder.0.join("password");
    fs::write(&password, &to.password).unwrap();
    let mut child = Command::new("restic")
        .args(["-r", &to.to, "-p"])
        .arg(&password)
        .args(["backup", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .env("RESTIC_CACHE_DIR", work.join("cache"))
        .spawn()
        .unwrap();
    for _ in 0..200 {
        if held() {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(held(), "the lock stays behind");
    restic.open(None).unwrap();
    assert!(!held());
    save(&restic, None, None, "x");
}

#[test]
fn a_damaged_repository_fails_the_check_and_gives_no_disk() {
    let folder = Folder::new();
    let to = folder.repository();
    let restic = Restic {
        to: &to,
        work: &folder.0.join("work"),
        gentle: true,
    };
    restic.open(None).unwrap();
    let disk = folder.disk("disk", &[7; 100_000]);
    let id = save(&restic, Some("notes"), Some(&disk), "{}");
    for pack in packs(&to.to) {
        fs::set_permissions(&pack, fs::Permissions::from_mode(0o600)).unwrap();
        let mut bytes = fs::read(&pack).unwrap();
        for byte in bytes.iter_mut().skip(20).step_by(7) {
            *byte ^= 0x55;
        }
        fs::write(&pack, bytes).unwrap();
    }
    let fresh = Restic {
        to: &to,
        work: &folder.0.join("new-box"),
        gentle: true,
    };
    let back = folder.0.join("back");
    assert!(fresh.fetch(&id, &back, 8).is_err());
    assert!(!back.exists(), "no half a disk");
    let restic = Restic {
        to: &to,
        work: &folder.0.join("checker"),
        gentle: true,
    };
    // Only a part is read each time, but a broken pack is found by reading all of them.
    let all = restic.run(&["check", "--read-data"], PATIENT, &|_| {});
    assert!(all.is_err());
}

#[test]
fn pruning_one_app_leaves_the_others_alone() {
    let folder = Folder::new();
    let to = folder.repository();
    let restic = Restic {
        to: &to,
        work: &folder.0.join("work"),
        gentle: true,
    };
    restic.open(None).unwrap();
    for app in ["a", "a", "a", "a", "b", "b"] {
        save(&restic, Some(app), None, app);
    }
    restic.prune(&[Some("a".into())]).unwrap();
    let found = restic.list().unwrap();
    let count = |app: &str| {
        found
            .iter()
            .filter(|s| s.app.as_deref() == Some(app))
            .count()
    };
    // Of one day, restic keeps the newest, and the oldest while it has fewer than asked for.
    assert_eq!((count("a"), count("b")), (2, 2));
}

#[test]
fn errors_do_not_repeat_secrets() {
    let to = Repository {
        to: "rest:https://me:hunter22@host/repo".into(),
        password: "the-password".into(),
        env: BTreeMap::from([("KEY".into(), "s3cr3t".into())]),
    };
    let said = hide(
        &to,
        "Fatal: https://me:hunter22@host said no to s3cr3t and the-password",
    );
    assert_eq!(
        said,
        "Fatal: https://me:[secret]@host said no to [secret] and [secret]"
    );
}

#[test]
fn a_disk_that_is_a_link_to_somewhere_on_the_box_is_refused() {
    let folder = Folder::new();
    let to = folder.repository();
    let restic = Restic {
        to: &to,
        work: &folder.0.join("work"),
        gentle: true,
    };
    restic.open(None).unwrap();
    // Whoever made the backup chose where it points, such as at another app's disk.
    let theirs = folder.disk("another", b"their secrets");
    let link = folder.0.join("link");
    std::os::unix::fs::symlink(&theirs, &link).unwrap();
    let id = save(&restic, Some("notes"), Some(&link), "{}");

    let back = folder.0.join("back");
    assert!(restic.fetch(&id, &back, 8).is_err());
    assert!(fs::symlink_metadata(&back).is_err());
}
