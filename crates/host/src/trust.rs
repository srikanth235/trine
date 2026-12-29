//! Which certificate authorities Trine believes when it connects to a registry or a project's page.
use ureq::tls::{RootCerts, TlsConfig};

/// The computer's own authorities, so that the one a company's proxy uses counts.
///
/// `SSL_CERT_FILE` replaces the system's file. OpenSSL, curl and Go still read the system's folder
/// then, and the platform verifier does not. A bundle that lacks a public authority would work for
/// every other program here, and fail in Trine.
pub fn tls() -> TlsConfig {
    let config = TlsConfig::builder();
    #[cfg(target_os = "linux")]
    if let Some(found) = linux::with_folder(
        std::env::var_os("SSL_CERT_FILE"),
        std::env::var_os("SSL_CERT_DIR"),
        openssl_probe::candidate_cert_dirs(),
    ) {
        return config.root_certs(found.into()).build();
    }
    config.root_certs(RootCerts::PlatformVerifier).build()
}

#[cfg(target_os = "linux")]
mod linux {
    use rustls_native_certs::load_certs_from_paths;
    use std::{ffi::OsString, path::Path};
    use ureq::tls::Certificate;

    /// The named file and the system's folders together. Nothing when the platform verifier
    /// already reads the right places: without the file, or when a folder is named as well.
    pub fn with_folder<'a>(
        file: Option<OsString>,
        folder: Option<OsString>,
        system: impl Iterator<Item = &'a Path>,
    ) -> Option<Vec<Certificate<'static>>> {
        let file = file.filter(|_| folder.is_none())?;
        let mut found = load_certs_from_paths(Some(file.as_ref()), None).certs;
        for folder in system {
            found.extend(load_certs_from_paths(None, Some(folder)).certs);
        }
        let found = found.iter().map(|c| Certificate::from_der(c).to_owned());
        Some(found.collect())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::fs;

        #[test]
        fn a_named_bundle_adds_to_the_systems_folder() {
            let dir = tempfile::tempdir().unwrap();
            let system = dir.path().join("certs");
            fs::create_dir(&system).unwrap();
            let bundle = dir.path().join("bundle.crt");
            let pem = |text: &[u8]| {
                let text = data_encoding::BASE64.encode(text);
                format!("-----BEGIN CERTIFICATE-----\n{text}\n-----END CERTIFICATE-----\n")
            };
            fs::write(&bundle, pem(b"the proxy's")).unwrap();
            fs::write(system.join("public.pem"), pem(b"a public one")).unwrap();

            let look = |file: Option<&Path>, folder: Option<&Path>| {
                let found = with_folder(
                    file.map(Into::into),
                    folder.map(Into::into),
                    [system.as_path()].into_iter(),
                );
                found.map(|all| all.iter().map(|c| c.der().to_vec()).collect::<Vec<_>>())
            };
            assert_eq!(
                look(Some(&bundle), None).unwrap(),
                [b"the proxy's".to_vec(), b"a public one".to_vec()]
            );
            // A bundle that isn't there leaves the system's.
            assert_eq!(
                look(Some(&dir.path().join("gone")), None).unwrap(),
                [b"a public one".to_vec()]
            );
            // Whoever names the folder too has chosen all of it.
            assert!(look(Some(&bundle), Some(&system)).is_none());
            assert!(look(None, None).is_none());
        }
    }
}
