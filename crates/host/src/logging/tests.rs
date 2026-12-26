use super::*;
use std::{os::unix::fs::symlink, sync::mpsc, time::Duration};

#[test]
fn the_files_never_exceed_their_budget_and_lines_survive_rotation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine");
    let old = older(&path);
    let service = older(&dir.path().join("engine.log"));
    fs::write(&service, b"unrelated").unwrap();
    let mut writer = Writer::new(&path).unwrap();
    for _ in 0..3 {
        let previous = writer.size;
        loop {
            let before = writer.size;
            writer.write(&[b'x'; RECORD]).unwrap();
            assert!(writer.size <= APP_LOG_FILE_BYTES);
            if writer.size < before {
                assert_eq!(fs::metadata(&old).unwrap().len(), before);
                assert!(before > previous);
                break;
            }
        }
        let lines = logs(&path, 2).unwrap();
        assert_eq!(lines.len(), 2);
        assert!(lines.iter().all(|l| l.text.len() == RECORD));
        assert_eq!(fs::metadata(&path).unwrap().len(), writer.size);
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
    }
    assert_eq!(fs::read(service).unwrap(), b"unrelated");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
}

#[test]
fn startup_keeps_complete_recent_records_from_unbounded_files() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("app");
    for (name, data) in [
        (&older(&path), "\n1 previous\n2 torn"),
        (&path, "\n3 current\n4 torn"),
    ] {
        let file = File::create(name).unwrap();
        file.set_len(3 * APP_LOG_FILE_BYTES).unwrap();
        // Reopen for append: the file offset is still zero.
        OpenOptions::new()
            .append(true)
            .open(name)
            .unwrap()
            .write_all(data.as_bytes())
            .unwrap();
    }
    let log = Log::open(&path).unwrap();
    log.note("restart");
    assert!(logs(&path, 0).unwrap().is_empty());
    let lines = logs(&path, u32::MAX).unwrap();
    assert_eq!(
        lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(),
        ["previous", "current", "restart"]
    );
    for name in [&path, &older(&path)] {
        assert!(fs::metadata(name).unwrap().len() < 128);
    }
}

#[test]
fn an_empty_line_flood_is_metered_and_capture_recovers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("app");
    let mut writer = Writer::new(&path).unwrap();
    let start = writer.since;
    for _ in 0..10000 {
        writer.record(b"", start);
    }
    assert!(writer.missed > 0);
    assert!(writer.size < APP_LOG_BURST_BYTES);
    assert_eq!(logs(&path, u32::MAX).unwrap().len(), MAX_LINES as usize);
    writer.record(b"[db] ready", start + Duration::from_secs(3));
    let lines = logs(&path, 3).unwrap();
    assert_eq!(lines[0].text.as_bytes(), PAUSED);
    assert!(lines[1].text.ends_with(" log lines omitted"));
    assert_eq!(lines[2].service.as_deref(), Some("db"));
    assert_eq!(lines[2].text, "ready");
}

#[test]
fn oversized_lines_are_omitted_whole_without_relabeling_their_tail() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("app");
    let log = Log::open(&path).unwrap();
    let mut data = vec![b'x'; RECORD * 8];
    data.extend_from_slice(b"[other] secret\n[db] ready\r\nlast");
    log.follow(data.as_slice());
    let lines = logs(&path, 10).unwrap();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0].text.as_bytes(), OVERSIZED);
    assert_eq!(lines[1].service.as_deref(), Some("db"));
    assert_eq!(lines[1].text, "ready");
    assert_eq!(lines[2].text, "last");
}

#[test]
fn log_aliases_cannot_read_modify_or_erase_another_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("app");
    let other = dir.path().join("other");
    fs::write(&other, "1 secret\n").unwrap();
    symlink(&other, &path).unwrap();
    assert!(Log::open(&path).is_err());
    assert!(logs(&path, 12).is_err());
    forget(&path);
    fs::hard_link(&other, older(&path)).unwrap();
    assert!(Log::open(&path).is_err());
    assert!(logs(&path, 12).is_err());
    forget(&path);
    let alias = dir.path().join("alias");
    symlink(dir.path(), &alias).unwrap();
    assert!(Log::open(&alias.join("other")).is_err());
    assert!(logs(&alias.join("other"), 1).is_err());
    forget(&alias.join("other"));
    assert_eq!(fs::read(&other).unwrap(), b"1 secret\n");
}

#[test]
fn a_failed_spawn_or_inherited_pipe_cannot_block_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("app");
    let log = Log::open(&path).unwrap();
    let (reader, mut writer) = io::pipe().unwrap();
    let (send, done) = mpsc::channel();
    let gone = dir.path().join("missing");
    writer.write_all(b"message\n").unwrap();
    let join = thread::spawn(move || {
        assert!(log.spawn(Command::new(gone)).is_err());
        drop(log.capture(reader).unwrap());
        send.send(()).unwrap();
    });
    done.recv_timeout(Duration::from_secs(3)).unwrap();
    drop(writer);
    join.join().unwrap();
    assert_eq!(logs(&path, 1).unwrap()[0].text, "message");
}
