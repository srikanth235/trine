//! Against the real restic, which has to be installed.
use super::*;
use std::{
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
    restic.save(app, 1000, disk, record, &|_| {}).unwrap()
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

    let back = folder.0.join("back");
    restic.fetch(&id, &back).unwrap();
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
    assert!(fresh.fetch(&id, &back).is_err());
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
fn credentials_are_only_read_from_a_file_that_others_can_not_read() {
    let folder = Folder::new();
    let file = folder.0.join("backup.env");
    assert!(credentials(&file).unwrap().is_empty());
    fs::write(
        &file,
        "# for s3\nAWS_ACCESS_KEY_ID=id\nAWS_SECRET_ACCESS_KEY=\"a secret\"\n",
    )
    .unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(credentials(&file).unwrap_err().contains("chmod 600"));
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    let read = credentials(&file).unwrap();
    assert_eq!(read["AWS_SECRET_ACCESS_KEY"], "a secret");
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
    assert!(restic.fetch(&id, &back).is_err());
    assert!(fs::symlink_metadata(&back).is_err());
}
