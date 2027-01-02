//! Linux runs microVMs under the packaged systemd sandbox and containers under
//! the standalone supervisor. Losing KVM must never switch a running installation.
use std::{
    env, fs,
    io::{self, Read},
    os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::Path,
};
use trine_core::host::Result;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Isolation {
    Kvm,
    Container(Runtime),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Runtime {
    Podman,
    Docker,
}
impl Runtime {
    pub fn program(self) -> &'static str {
        match self {
            Self::Podman => "podman",
            Self::Docker => "docker",
        }
    }
}
impl Isolation {
    pub fn name(self) -> &'static str {
        match self {
            Self::Kvm => "kvm",
            Self::Container(Runtime::Podman) => "podman",
            Self::Container(Runtime::Docker) => "docker",
        }
    }
}

fn present(program: &str) -> bool {
    // Asking whether an app is up also chooses the supervisor. Avoid running a
    // container client on every status query.
    env::var_os("PATH").is_some_and(|paths| {
        env::split_paths(&paths).any(|dir| {
            fs::metadata(dir.join(program))
                .is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0)
        })
    })
}
fn kvm_here() -> Result<bool> {
    // Only the runner can open KVM under systemd. An inspection error should
    // never silently change the boundary the owner gets.
    match fs::metadata("/dev/kvm") {
        Ok(device) if device.file_type().is_char_device() => Ok(true),
        Ok(_) => Err("/dev/kvm is not a character device.".into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("Cannot inspect /dev/kvm: {e}")),
    }
}

fn installed_runtime(text: &str) -> Result<&str> {
    match text.strip_suffix('\n').unwrap_or(text) {
        value @ ("podman" | "docker") => Ok(value),
        _ => Err("Expected podman or docker in /etc/trine/standalone-runtime.".into()),
    }
}

// The installer records the same selection the supervised engine receives.
// An invalid file must not cause a switch to a different isolation mode.
fn preference(explicit: Option<std::ffi::OsString>, path: &Path) -> Result<String> {
    if let Some(value) = explicit {
        return value
            .into_string()
            .map(|s| s.to_ascii_lowercase())
            .map_err(|_| "TRINE_ISOLATION must be text.".into());
    }
    let unsafe_file = || {
        format!(
            "{} must be a root-owned file in a private or read-only directory.",
            path.display()
        )
    };
    let file = match fs::File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok("auto".into()),
        Err(e) => return Err(crate::disks::failed(path)(e)),
    };
    let parent = fs::symlink_metadata(path.parent().ok_or_else(unsafe_file)?)
        .map_err(crate::disks::failed(path))?;
    let meta = file.metadata().map_err(crate::disks::failed(path))?;
    if !parent.is_dir()
        || !meta.is_file()
        || [parent, meta]
            .iter()
            .any(|m| m.uid() != 0 || m.mode() & 0o022 != 0)
    {
        return Err(unsafe_file());
    }
    let mut text = String::new();
    file.take(16)
        .read_to_string(&mut text)
        .map_err(crate::disks::failed(path))?;
    installed_runtime(&text).map(str::to_owned)
}

/// Picks the isolation this box can use. `TRINE_ISOLATION` overrides the choice:
/// `kvm`, `podman`, `docker` or `auto`.
pub fn choose() -> Result<Isolation> {
    // On a Mac the runner uses Hypervisor.framework and launchd.
    if cfg!(target_os = "macos") {
        return Ok(Isolation::Kvm);
    }
    configured(trine_core::paths::systemd())
}

/// A manual invocation of 'trine serve' precedes the supervisor setting
/// TRINE_STANDALONE for its children, even when PID 1 is systemd.
pub fn standalone() -> Result<Runtime> {
    if cfg!(target_os = "macos") {
        return Err("A Mac uses its packaged VM services.".into());
    }
    match configured(false)? {
        Isolation::Container(runtime) => Ok(runtime),
        Isolation::Kvm => Err("KVM requires the packaged systemd services.".into()),
    }
}

fn configured(systemd: bool) -> Result<Isolation> {
    let wanted = preference(
        env::var_os("TRINE_ISOLATION"),
        Path::new("/etc/trine/standalone-runtime"),
    )?;
    choose_from(&wanted, systemd, kvm_here, present)
}
fn choose_from(
    wanted: &str,
    systemd: bool,
    kvm: impl FnOnce() -> Result<bool>,
    present: impl Fn(&str) -> bool,
) -> Result<Isolation> {
    const NEEDS_SYSTEMD: &str = "KVM requires Trine's packaged systemd services. Install those services, or explicitly select TRINE_ISOLATION=podman or TRINE_ISOLATION=docker for a standalone container installation.";
    match wanted {
        "kvm" if !systemd => Err(NEEDS_SYSTEMD.into()),
        "auto" | "" | "kvm" => {
            if kvm()? {
                return if systemd {
                    Ok(Isolation::Kvm)
                } else {
                    Err(NEEDS_SYSTEMD.into())
                };
            }
            if systemd {
                return Err("The packaged VM service needs /dev/kvm. Restore KVM access before starting apps. Containers require a separate standalone installation.".into());
            }
            [Runtime::Podman, Runtime::Docker]
                .into_iter()
                .find(|runtime| present(runtime.program()))
                .map(Isolation::Container)
                .ok_or_else(|| "This box has no /dev/kvm and neither Podman nor Docker. Install Podman, or use a box with virtualisation.".into())
        }
        "podman" | "docker" if systemd => Err(
            "Use the standalone supervisor for containers. The packaged VM service requires KVM."
                .into(),
        ),
        "podman" if present("podman") => Ok(Isolation::Container(Runtime::Podman)),
        "docker" if present("docker") => Ok(Isolation::Container(Runtime::Docker)),
        "podman" | "docker" => Err(format!(
            "TRINE_ISOLATION={wanted}, but {wanted} isn't installed."
        )),
        _ => Err("TRINE_ISOLATION isn't known. Use auto, kvm, podman or docker.".into()),
    }
}

/// Whether apps can run here at all.
pub fn can_run() -> Result {
    choose().map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_installer_can_pin_one_runtime_and_the_environment_overrides_it() {
        assert_eq!(installed_runtime("podman\n").unwrap(), "podman");
        assert_eq!(installed_runtime("docker").unwrap(), "docker");
        for invalid in ["", "auto", "podman\nextra", "docker\n\n"] {
            assert!(installed_runtime(invalid).is_err());
        }
        let non_file = Path::new("/");
        assert_eq!(preference(Some("KVM".into()), non_file).unwrap(), "kvm");
        assert!(preference(None, non_file).is_err());
        let missing = std::env::temp_dir().join(format!("trine-absent-{}", std::process::id()));
        assert_eq!(preference(None, &missing).unwrap(), "auto");
    }

    #[test]
    fn auto_keeps_kvm_without_probing_container_clients() {
        let unused = |_: &str| panic!("no container check expected");
        assert_eq!(
            choose_from("auto", true, || Ok(true), unused).unwrap(),
            Isolation::Kvm
        );
        assert!(choose_from("auto", true, || Err("unreadable".into()), unused).is_err());
        assert!(choose_from("kvm", true, || Ok(false), unused).is_err());
        assert!(choose_from("auto", true, || Ok(false), unused).is_err());
        assert!(choose_from("docker", true, || Ok(false), unused).is_err());
    }

    #[test]
    fn standalone_cannot_launch_a_vm_or_implicitly_change_its_isolation() {
        for wanted in ["auto", "kvm", ""] {
            let error = choose_from(wanted, false, || Ok(true), |_| true).unwrap_err();
            assert!(error.contains("systemd") && error.contains("podman"));
        }
        assert!(choose_from("kvm", false, || Ok(false), |_| true).is_err());
    }

    #[test]
    fn auto_tries_podman_before_docker() {
        assert_eq!(
            choose_from("auto", false, || Ok(false), |_| true).unwrap(),
            Isolation::Container(Runtime::Podman)
        );
        assert_eq!(
            choose_from("", false, || Ok(false), |name| name == "docker").unwrap(),
            Isolation::Container(Runtime::Docker)
        );
        assert!(choose_from("auto", false, || Ok(false), |_| false).is_err());
    }

    #[test]
    fn explicit_choice_never_changes_to_another_runtime() {
        let unused = || panic!("no KVM check expected");
        assert_eq!(
            choose_from("podman", false, unused, |name| name == "podman").unwrap(),
            Isolation::Container(Runtime::Podman)
        );
        assert_eq!(
            choose_from("docker", false, unused, |_| true).unwrap(),
            Isolation::Container(Runtime::Docker)
        );
        assert!(choose_from("docker", false, unused, |name| name == "podman").is_err());
        assert!(choose_from("unknown", false, unused, |_| true).is_err());
    }
}
