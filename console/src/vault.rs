use std::{
    fs::File,
    io::{self, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    process::Command,
};

const HEADER: &[u8] = b"TRINE01";
const NONCE: usize = 24;
const TAG: usize = 16;
const MAX: usize = 1024 * 1024;
const OVERHEAD: usize = HEADER.len() + NONCE + TAG;

#[link(name = "libsodium.so.23", kind = "dylib", modifiers = "+verbatim")]
unsafe extern "C" {
    fn sodium_init() -> i32;
    fn sodium_memzero(p: *mut u8, len: usize);
    fn randombytes_buf(p: *mut u8, len: usize);
    fn crypto_aead_xchacha20poly1305_ietf_encrypt(
        out: *mut u8,
        written: *mut u64,
        msg: *const u8,
        len: u64,
        ad: *const u8,
        adlen: u64,
        secret: *const u8,
        nonce: *const u8,
        key: *const u8,
    ) -> i32;
    fn crypto_aead_xchacha20poly1305_ietf_decrypt(
        out: *mut u8,
        written: *mut u64,
        secret: *mut u8,
        msg: *const u8,
        len: u64,
        ad: *const u8,
        adlen: u64,
        nonce: *const u8,
        key: *const u8,
    ) -> i32;
}

#[derive(Clone, Copy)]
pub enum Record {
    Settings,
    Job,
    Rollback,
}

impl Record {
    fn domain(self) -> &'static [u8] {
        match self {
            Self::Settings => b"trine/v1/settings",
            Self::Job => b"trine/v1/job",
            Self::Rollback => b"trine/v1/rollback",
        }
    }
    pub fn seal(self, data: &[u8]) -> io::Result<Vec<u8>> {
        Key::load()?.encrypt(self, data)
    }
    pub fn read(self, path: &str) -> io::Result<Vec<u8>> {
        self.read_with(path, &Key::load()?)
    }
    pub fn read_with(self, path: &str, key: &Key) -> io::Result<Vec<u8>> {
        key.decrypt(self, &private(Path::new(path), MAX + OVERHEAD)?)
    }
}

fn unavailable() -> io::Error {
    io::Error::other("Encrypted settings unavailable or unauthenticated")
}

fn private(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.uid() != 0
        || meta.nlink() != 1
        || meta.mode() & 0o077 != 0
        || meta.len() > limit as u64
    {
        return Err(unavailable());
    }
    let mut data = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut data)?;
    if data.len() > limit {
        return Err(unavailable());
    }
    Ok(data)
}

pub struct Key(Vec<u8>);

impl Drop for Key {
    fn drop(&mut self) {
        unsafe { sodium_memzero(self.0.as_mut_ptr(), self.0.len()) }
    }
}

impl Key {
    fn new(data: Vec<u8>) -> io::Result<Self> {
        let key = Self(data);
        if key.0.len() != 32 || unsafe { sodium_init() } < 0 {
            return Err(unavailable());
        }
        Ok(key)
    }
    /// Reads a raw key, such as the copy kept in backups.
    pub fn open(path: &str) -> io::Result<Self> {
        Self::new(private(Path::new(path), 32)?)
    }
    pub fn bytes(&self) -> &[u8] {
        &self.0
    }
    /// This Pi's key.
    pub fn load() -> io::Result<Self> {
        if let Some(dir) = std::env::var_os("CREDENTIALS_DIRECTORY") {
            return Self::new(private(&Path::new(&dir).join("trine-store"), 32)?);
        }
        let output = Command::new("/usr/bin/systemd-creds")
            .env_clear()
            .args([
                "--newline=no",
                "--name=trine-store",
                "decrypt",
                "/etc/trine/app-store.cred",
                "-",
            ])
            .output()?;
        if !output.status.success() {
            return Err(unavailable());
        }
        Self::new(output.stdout)
    }
    fn encrypt(&self, record: Record, data: &[u8]) -> io::Result<Vec<u8>> {
        if data.is_empty() || data.len() > MAX {
            return Err(unavailable());
        }
        let mut bytes = vec![0; OVERHEAD + data.len()];
        let (prefix, rest) = bytes.split_at_mut(HEADER.len());
        prefix.copy_from_slice(HEADER);
        let (nonce, out) = rest.split_at_mut(NONCE);
        let ad = record.domain();
        let mut n = 0;
        let result = unsafe {
            randombytes_buf(nonce.as_mut_ptr(), nonce.len());
            crypto_aead_xchacha20poly1305_ietf_encrypt(
                out.as_mut_ptr(),
                &mut n,
                data.as_ptr(),
                data.len() as u64,
                ad.as_ptr(),
                ad.len() as u64,
                std::ptr::null(),
                nonce.as_ptr(),
                self.0.as_ptr(),
            )
        };
        if result != 0 || n != out.len() as u64 {
            return Err(unavailable());
        }
        Ok(bytes)
    }
    fn decrypt(&self, record: Record, bytes: &[u8]) -> io::Result<Vec<u8>> {
        if bytes.len() <= OVERHEAD || bytes.len() > MAX + OVERHEAD || !bytes.starts_with(HEADER) {
            return Err(unavailable());
        }
        let (nonce, data) = bytes[HEADER.len()..].split_at(NONCE);
        let ad = record.domain();
        let mut out = vec![0; data.len() - TAG];
        let mut n = 0;
        let result = unsafe {
            crypto_aead_xchacha20poly1305_ietf_decrypt(
                out.as_mut_ptr(),
                &mut n,
                std::ptr::null_mut(),
                data.as_ptr(),
                data.len() as u64,
                ad.as_ptr(),
                ad.len() as u64,
                nonce.as_ptr(),
                self.0.as_ptr(),
            )
        };
        if result != 0 || n != out.len() as u64 {
            return Err(unavailable());
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn authenticated_records() {
        let key = Key::new(vec![7; 32]).unwrap();
        let msg = b"private fixture";
        for kind in [Record::Settings, Record::Job, Record::Rollback] {
            let mut bytes = key.encrypt(kind, msg).unwrap();
            assert_ne!(key.encrypt(kind, msg).unwrap(), bytes);
            assert_eq!(key.decrypt(kind, &bytes).unwrap(), msg);
            assert!(
                Key::new(vec![5; 32])
                    .unwrap()
                    .decrypt(kind, &bytes)
                    .is_err()
            );
            for len in 0..bytes.len() {
                assert!(key.decrypt(kind, &bytes[..len]).is_err());
            }
            for i in 0..bytes.len() {
                bytes[i] ^= 1;
                assert!(key.decrypt(kind, &bytes).is_err());
                bytes[i] ^= 1;
            }
        }
    }
    #[test]
    fn refuses_other_records_and_plaintext() {
        let key = Key::new(vec![3; 32]).unwrap();
        let data = key.encrypt(Record::Job, b"{}").unwrap();
        assert!(key.decrypt(Record::Rollback, &data).is_err());
        assert!(key.decrypt(Record::Settings, &data).is_err());
        assert!(key.decrypt(Record::Settings, b"{}").is_err());
        assert!(key.encrypt(Record::Settings, &vec![1; MAX + 1]).is_err());
        assert!(Key::new(vec![0; 31]).is_err());
    }
}
