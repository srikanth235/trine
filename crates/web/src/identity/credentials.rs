//! Only an administrator can enroll a person. The web user may read the
//! verifier and authenticator seed, and may write only the replay ledger.
use super::{Credentials, random};
use argon2::{Argon2, Params, Version};
use data_encoding::BASE32_NOPAD;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{BufReader, Read, Seek, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt, chown, fchown},
    path::PathBuf,
};
use subtle::ConstantTimeEq;
use totp_rs::{Algorithm, TOTP};
use trine_core::{manifest::is_name, paths::Paths};

#[derive(Serialize, Deserialize)]
struct Record {
    salt: [u8; 16],
    hash: [u8; 32],
    seed: [u8; 20],
}

fn verifier(password: &str, salt: &[u8; 16]) -> Option<[u8; 32]> {
    let mut out = [0; 32];
    // These parameters are part of the record format. Dependency upgrades
    // must not change the verifier for previously enrolled users.
    let params = Params::new(19 * 1024, 2, 1, Some(out.len())).ok()?;
    Argon2::new(argon2::Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), salt, &mut out)
        .ok()?;
    Some(out)
}

// The salt also identifies this enrollment. Re-enrolling the same user
// invalidates all previously issued sessions, even with the same password.
pub(super) type Generation = [u8; 16];

fn directory(paths: &Paths) -> PathBuf {
    paths.config.with_file_name("identities")
}

fn group() -> Result<u32, String> {
    let name = if cfg!(target_os = "macos") {
        c"_trineweb"
    } else {
        c"trine-web"
    };
    let mut buf = vec![0; 16384];
    // SAFETY: getgrnam_r initializes the group on success. Its string
    // pointers are valid while buf lives. Only the numeric gid escapes.
    unsafe {
        let mut entry = std::mem::MaybeUninit::uninit();
        let mut result = std::ptr::null_mut();
        if libc::getgrnam_r(
            name.as_ptr(),
            entry.as_mut_ptr(),
            buf.as_mut_ptr(),
            buf.len(),
            &mut result,
        ) != 0
            || result.is_null()
        {
            return Err("Install the Trine web service first.".into());
        }
        Ok((*result).gr_gid)
    }
}

fn writable(paths: &Paths, user: &str) -> Result<(PathBuf, u32), String> {
    if !is_name(user) {
        return Err("Use a lowercase name with at most 32 letters, digits and hyphens. Begin with a letter.".into());
    }
    // SAFETY: geteuid takes no arguments and cannot fail.
    if unsafe { libc::geteuid() } != 0 {
        return Err("Enroll or remove an identity as root on the server.".into());
    }
    let gid = group()?;
    let dir = directory(paths);
    let setup = || -> std::io::Result<()> {
        let metadata = fs::symlink_metadata(&dir)?;
        if !metadata.is_dir() || metadata.uid() != 0 || metadata.mode() & 0o027 != 0 {
            return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        }
        chown(&dir, None, Some(gid))?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o750))
    };
    if let Err(error) = fs::DirBuilder::new().mode(0o700).create(&dir)
        && error.kind() != std::io::ErrorKind::AlreadyExists
    {
        return Err("Cannot create the private identities directory.".into());
    }
    setup().map_err(|_| "Check ownership and permissions of the private identities directory.")?;
    Ok((dir.join(user), gid))
}

/// Returns the TOTP seed once, for the trusted terminal only.
pub fn enroll(paths: &Paths, user: &str, password: &str) -> Result<String, String> {
    if password.trim().chars().count() < 12 || password.len() > 256 {
        return Err(
            "Choose at least 12 characters excluding outer spaces and at most 256 bytes.".into(),
        );
    }
    let (path, gid) = writable(paths, user)?;
    let (salt, seed) = (
        random().ok_or("Random source unavailable.")?,
        random().ok_or("Random source unavailable.")?,
    );
    let hash = verifier(password, &salt).ok_or("Cannot create the password verifier.")?;
    let contents = serde_json::to_vec(&Record { salt, hash, seed })
        .map_err(|_| "Cannot prepare the identity.")?;
    let staged = path.with_file_name(format!(".{}", BASE32_NOPAD.encode(&salt)));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&staged)
        .map_err(|_| "Cannot create this identity.")?;
    // A failed re-enrollment must leave the old account usable.
    let mut save = || -> std::io::Result<()> {
        file.write_all(&contents)?;
        file.sync_all()?;
        fchown(&file, None, Some(gid))?;
        file.set_permissions(fs::Permissions::from_mode(0o640))?;
        fs::rename(&staged, &path)
    };
    if save().is_err() {
        let _ = fs::remove_file(staged);
        return Err("Cannot save the identity. Check disk space and permissions.".into());
    }
    Ok(BASE32_NOPAD.encode(&seed))
}

pub fn remove(paths: &Paths, user: &str) -> Result<(), String> {
    let (path, _) = writable(paths, user)?;
    fs::remove_file(path)
        .map_err(|_| "Cannot remove this identity. Check its name and permissions.".into())
}

impl Credentials {
    pub(super) fn new(paths: &Paths) -> Self {
        let owner = if paths.config == Paths::default().config {
            0
        } else {
            // SAFETY: a simulated server and its fixture files share a uid.
            unsafe { libc::geteuid() }
        };
        Self {
            folder: directory(paths),
            ledger: paths.state.with_file_name("trine-web"),
            owner,
        }
    }

    fn record(&self, user: &str) -> Option<Record> {
        if !is_name(user) {
            return None;
        }
        // SAFETY: getegid takes no arguments and cannot fail.
        let group = unsafe { libc::getegid() };
        let private = |meta: &fs::Metadata| {
            meta.uid() == self.owner
                && meta.mode() & 0o027 == 0
                && (meta.mode() & 0o050 == 0 || meta.gid() == group)
        };
        let meta = fs::symlink_metadata(&self.folder).ok()?;
        if !meta.is_dir() || !private(&meta) {
            return None;
        }
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(self.folder.join(user))
            .ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() || !private(&meta) || meta.nlink() != 1 || meta.len() > 1024 {
            return None;
        }
        serde_json::from_reader(BufReader::new(file.take(1024))).ok()
    }

    // Check only the explicit names in one approved policy. Avoid listing
    // the directory or sending individual account details to the engine.
    pub(super) async fn missing_enrollments(&self, users: &[String]) -> usize {
        let count = users.len();
        if count == 0 || count > 32 {
            return count;
        }
        let store = self.clone();
        let names = users.to_owned();
        tokio::task::spawn_blocking(move || {
            names
                .iter()
                .filter(|name| store.record(name).is_none())
                .count()
        })
        .await
        .unwrap_or(count)
    }

    pub(super) async fn current(&self, user: String, generation: Generation) -> bool {
        let store = self.clone();
        tokio::task::spawn_blocking(move || {
            store.record(&user).is_some_and(|r| r.salt == generation)
        })
        .await
        .unwrap_or(false)
    }

    // The same code must not open two apps or be usable again after a restart.
    // An unsafe directory or malformed or unwritable ledger blocks login.
    fn accept_once(&self, user: &str, step: u64) -> std::io::Result<bool> {
        // SAFETY: geteuid takes no arguments and cannot fail.
        let owner = unsafe { libc::geteuid() };
        let protected = |meta: &fs::Metadata| meta.uid() == owner && meta.mode() & 0o077 == 0;
        let directory = fs::symlink_metadata(&self.ledger)?;
        if !directory.is_dir() || !protected(&directory) {
            return Ok(false);
        }
        let path = self.ledger.join(format!("mfa-{user}"));
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .mode(0o600)
            .open(path)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.nlink() != 1 || !protected(&meta) {
            return Ok(false);
        }
        file.lock()?;
        let length = file.metadata()?.len();
        if length != 0 && length != 8 {
            return Ok(false);
        }
        if length != 0 {
            let mut old = [0; 8];
            file.read_exact(&mut old)?;
            if step <= u64::from_le_bytes(old) {
                return Ok(false);
            }
            file.rewind()?;
        }
        file.write_all(&step.to_le_bytes())?;
        file.sync_all()?;
        File::open(&self.ledger)?.sync_all()?;
        Ok(true)
    }

    pub(super) fn verify(
        &self,
        user: &str,
        allowed: bool,
        password: &str,
        code: &str,
        when: u64,
    ) -> Option<Generation> {
        let record = self.record(user);
        // Even an unknown name pays the same password hashing cost.
        let salt = record.as_ref().map_or([0; 16], |r| r.salt);
        let hash = verifier(password, &salt)?;
        let record = record?;
        let otp = TOTP::new(Algorithm::SHA1, 6, 0, 30, record.seed.to_vec()).ok()?;
        if allowed
            && bool::from(hash.ct_eq(&record.hash))
            && otp.check(code, when)
            && self.accept_once(user, when / 30).ok()?
        {
            Some(salt)
        } else {
            None
        }
    }
}

#[cfg(test)]
pub(super) fn fixture(paths: &Paths, user: &str, password: &str, seed: [u8; 20]) {
    let salt = random().unwrap();
    let hash = verifier(password, &salt).unwrap();
    let store = Credentials::new(paths);
    for dir in [&store.folder, &store.ledger] {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .unwrap();
    }
    let file = OpenOptions::new()
        .mode(0o600)
        .write(true)
        .create_new(true)
        .open(store.folder.join(user))
        .unwrap();
    serde_json::to_writer(file, &Record { salt, hash, seed }).unwrap();
}
