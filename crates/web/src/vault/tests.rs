use super::*;
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    net::TcpStream,
    os::unix::fs::{MetadataExt, PermissionsExt, symlink},
    process::{Command, Stdio},
    thread,
    time::Instant,
};

const SECRET: &str = "only-a-synthetic-vault-test-token-123";
const MIB: u64 = 1 << 20;

struct Server {
    address: SocketAddr,
    _runtime: tokio::runtime::Runtime,
}
impl Server {
    fn new(path: &Path, quota: u64) -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let listener = runtime.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
        let address = listener.local_addr().unwrap();
        runtime.spawn(run(listener, Vault::open(path, quota, SECRET).unwrap()));
        Self {
            address,
            _runtime: runtime,
        }
    }

    fn start(&self, method: &str, path: &str, len: usize, auth: bool) -> TcpStream {
        let mut conn = TcpStream::connect(self.address).unwrap();
        conn.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let token = if auth {
            format!(
                "Authorization: Basic {}\r\n",
                BASE64.encode(format!("trine:{SECRET}").as_bytes())
            )
        } else {
            String::new()
        };
        write!(conn,"{method} {path} HTTP/1.1\r\nHost: vault\r\n{token}Connection: close\r\nContent-Length: {len}\r\n\r\n").unwrap();
        conn
    }

    fn answer(mut conn: TcpStream, status: u16) -> Vec<u8> {
        let mut data = vec![];
        conn.read_to_end(&mut data).unwrap();
        let at = data.windows(4).position(|x| x == b"\r\n\r\n").unwrap();
        let header = std::str::from_utf8(&data[..at]).unwrap();
        assert!(
            header.starts_with(&format!("HTTP/1.1 {status} ")),
            "{header}"
        );
        data[at + 4..].to_vec()
    }

    fn request(&self, method: &str, path: &str, data: &[u8], status: u16) -> Vec<u8> {
        let mut conn = self.start(method, path, data.len(), true);
        conn.write_all(data).unwrap();
        Self::answer(conn, status)
    }

    fn quota(&self) -> Value {
        serde_json::from_slice(&self.request("GET", "/trine-quota", &[], 200)).unwrap()
    }

    fn adjust(&self, old: u64, new: u64, status: u16) {
        let payload = json!({"expected_bytes":old*MIB,"limit_bytes":new*MIB});
        self.request(
            "PUT",
            "/trine-quota",
            payload.to_string().as_bytes(),
            status,
        );
    }

    fn wait_used(&self, test: impl Fn(u64) -> bool) {
        for _ in 0..100 {
            if test(self.quota()["used_bytes"].as_u64().unwrap()) {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        panic!("quota did not settle");
    }

    fn restic(&self, args: &[&str]) {
        let mut child = Command::new("restic")
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("RESTIC_PASSWORD", "only-for-disposable-restic")
            .env("RESTIC_REST_USERNAME", "trine")
            .env("RESTIC_REST_PASSWORD", SECRET)
            .env(
                "RESTIC_REPOSITORY",
                format!("rest:http://{}/", self.address),
            )
            .args(["--no-cache", "--quiet"])
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let start = Instant::now();
        while child.try_wait().unwrap().is_none() {
            if start.elapsed() > Duration::from_secs(60) {
                let _ = child.kill();
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        let result = child.wait_with_output().unwrap();
        assert!(
            result.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
}

#[test]
fn restic_can_restore_a_full_vault_and_prune_after_space_is_reclaimed() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("vault");
    let source = temp.path().join("source");
    fs::create_dir(&source).unwrap();
    let payload = source.join("app");
    let vault = Server::new(&root, 8);
    vault.restic(&["init"]);
    fs::write(&payload, b"first").unwrap();
    vault.restic(&["backup", source.to_str().unwrap()]);
    fs::write(&payload, b"second version").unwrap();
    vault.restic(&["backup", source.to_str().unwrap()]);
    let free = vault.quota()["available_bytes"].as_u64().unwrap();
    let block = root.metadata().unwrap().blksize().max(4096);
    let dummy = format!("/data/{}", "a".repeat(64));
    vault.request("POST", &dummy, &vec![1; (free - block) as usize], 200);
    assert_eq!(vault.quota()["available_bytes"], 0);
    vault.request("POST", &format!("/data/{}", "b".repeat(64)), b"x", 507);
    vault.restic(&["snapshots"]);
    let target = temp.path().join("restore");
    vault.restic(&[
        "restore",
        &format!("latest:{}", source.display()),
        "--target",
        target.to_str().unwrap(),
        "--verify",
    ]);
    assert_eq!(fs::read(target.join("app")).unwrap(), b"second version");
    vault.request("DELETE", &dummy, &[], 200);
    vault.restic(&["forget", "--keep-last=1", "--prune"]);
    vault.restic(&["check", "--read-data"]);
}

#[test]
fn concurrent_uploads_are_charged_before_the_first_byte_and_abort_releases_space() {
    let temp = tempfile::tempdir().unwrap();
    let vault = Server::new(&temp.path().join("vault"), 8);
    let before = vault.quota()["used_bytes"].as_u64().unwrap();
    let first = format!("/data/{}", "1".repeat(64));
    let second = format!("/data/{}", "2".repeat(64));
    let upload = vault.start("POST", &first, 6 << 20, true);
    vault.wait_used(|n| n > before);
    vault.adjust(8, 7, 409);
    Server::answer(vault.start("POST", &second, 6 << 20, true), 507);
    vault.request("GET", &first, &[], 404);
    drop(upload);
    vault.wait_used(|n| n == before);
    vault.request("POST", &first, b"safe", 200);
    vault.request("POST", &first, b"changed", 409);
    assert_eq!(vault.request("GET", &first, &[], 200), b"safe");
}

#[test]
fn quota_changes_are_private_conditional_durable_and_bounded_by_the_cli() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("vault");
    let vault = Server::new(&root, 16);
    Server::answer(vault.start("GET", "/trine-quota", 0, false), 401);
    Server::answer(vault.start("PUT", "/trine-quota", 0, false), 401);
    vault.adjust(16, 10, 200);
    vault.adjust(16, 8, 409);
    vault.adjust(10, 17, 507);
    vault.adjust(10, 4, 507);
    vault.adjust(10, 5, 507);
    vault.request(
        "PUT",
        "/trine-quota",
        br#"{"expected_bytes":10485760,"limit_bytes":5012345}"#,
        400,
    );
    assert_eq!(vault.quota()["limit_bytes"], 10 * MIB);
    drop(vault);
    let vault = Server::new(&root, 24);
    assert_eq!(vault.quota()["limit_bytes"], 10 * MIB);
    assert_eq!(vault.quota()["maximum_bytes"], 24 * MIB);
    vault.adjust(10, 19, 200);
    assert_eq!(vault.quota()["limit_bytes"], 19 * MIB);
}

#[test]
fn only_an_owned_dedicated_private_directory_and_exact_restic_names_are_allowed() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("vault");
    assert!(serve(&root, "0.0.0.0:0".parse().unwrap(), 4, SECRET).is_err());
    assert!(Vault::open(&root, 4, "short").is_err());
    let vault = Server::new(&root, 8);
    assert!(Vault::open(&root, 8, SECRET).is_err());
    for bad in [
        "/../config",
        "/data/../config",
        "/data/%2e%2e",
        "/keys/short",
        "/trine-quota?secret=x",
        "/snapshot/",
    ] {
        vault.request("GET", bad, &[], 400);
    }
    let outside = temp.path().join("unrelated");
    fs::write(&outside, b"private").unwrap();
    let hash = "e".repeat(64);
    let path = format!("/data/{hash}");
    vault.request("POST", &path, b"abc", 200);
    let object = root.join(format!("data-{hash}"));
    fs::remove_file(&object).unwrap();
    symlink(&outside, &object).unwrap();
    vault.request("GET", &path, &[], 500);
    vault.request("DELETE", &path, &[], 500);
    drop(vault);
    assert!(Vault::open(&root, 8, SECRET).is_err());
    assert_eq!(fs::read(&outside).unwrap(), b"private");
    fs::remove_file(&object).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(Vault::open(&root, 8, SECRET).is_err());
}

#[test]
fn restart_discards_incomplete_uploads_and_preserves_published_files() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("vault");
    let vault = Server::new(&root, 8);
    let id = "a".repeat(64);
    let endpoint = format!("/data/{id}");
    vault.request("POST", &endpoint, b"valid", 200);
    let used = vault.quota()["used_bytes"].as_u64().unwrap();
    drop(vault);
    // A cut after publication, and another while writing an unrelated pack.
    fs::hard_link(
        root.join(format!("data-{id}")),
        root.join(format!(".upload-data-{id}")),
    )
    .unwrap();
    let incomplete = root.join(format!(".upload-data-{}", "b".repeat(64)));
    fs::write(&incomplete, b"partial").unwrap();
    fs::set_permissions(&incomplete, fs::Permissions::from_mode(0o600)).unwrap();
    let vault = Server::new(&root, 16);
    assert_eq!(vault.quota()["limit_bytes"], 16 * MIB);
    assert_eq!(vault.quota()["used_bytes"], used);
    assert_eq!(vault.request("GET", &endpoint, &[], 200), b"valid");
    assert!(!incomplete.exists());
    drop(vault);
    let store = Store::open(&root, 16).unwrap();
    let key = format!("data-{id}");
    let reader = store.read(&key).unwrap();
    assert_eq!(store.remove(&key), Err(CONFLICT));
    drop(reader);
    store.remove(&key).unwrap();
    assert!(store.quota().unwrap().used_bytes < used);
}
