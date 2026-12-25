//! How apps are kept apart: a microVM when the processor can, otherwise a container.
use crate::run::run_any;
use std::{env, path::Path};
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

fn wanted() -> String {
    env::var("TRINE_ISOLATION")
        .unwrap_or_else(|_| "auto".into())
        .to_ascii_lowercase()
}
fn present(program: &str) -> bool {
    run_any(program, &["--version"])
        .ok()
        .is_some_and(|(code, ..)| code == Some(0))
}
fn kvm_here() -> bool {
    if cfg!(target_os = "macos") {
        return true;
    }
    Path::new("/dev/kvm").exists()
}

/// Picks the isolation this box can use. `TRINE_ISOLATION` overrides the choice:
/// `kvm`, `podman`, `docker` or `auto`.
pub fn choose() -> Result<Isolation> {
    choose_from(&wanted(), kvm_here(), present("podman"), present("docker"))
}
pub fn choose_from(wanted: &str, kvm: bool, podman: bool, docker: bool) -> Result<Isolation> {
    match wanted {
        "kvm" if kvm => Ok(Isolation::Kvm),
        "kvm" => Err(
            "TRINE_ISOLATION=kvm, but /dev/kvm is missing. Use podman, or a box with virtualisation."
                .into(),
        ),
        "podman" if podman => Ok(Isolation::Container(Runtime::Podman)),
        "podman" => Err("TRINE_ISOLATION=podman, but podman isn't installed.".into()),
        "docker" if docker => Ok(Isolation::Container(Runtime::Docker)),
        "docker" => Err("TRINE_ISOLATION=docker, but docker isn't installed.".into()),
        "auto" | "" => {
            if kvm {
                Ok(Isolation::Kvm)
            } else if podman {
                Ok(Isolation::Container(Runtime::Podman))
            } else if docker {
                Ok(Isolation::Container(Runtime::Docker))
            } else {
                Err(
                    "This box has no /dev/kvm and neither Podman nor Docker. Install Podman, or use a box with virtualisation."
                        .into(),
                )
            }
        }
        other => Err(format!(
            "TRINE_ISOLATION={other} isn't known. Use auto, kvm, podman or docker."
        )),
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
    fn kvm_is_kept_when_it_is_there() {
        assert_eq!(
            choose_from("auto", true, true, true).unwrap(),
            Isolation::Kvm
        );
        assert_eq!(
            choose_from("auto", false, true, true).unwrap(),
            Isolation::Container(Runtime::Podman)
        );
        assert_eq!(
            choose_from("auto", false, false, true).unwrap(),
            Isolation::Container(Runtime::Docker)
        );
        assert!(choose_from("auto", false, false, false).is_err());
        assert!(choose_from("kvm", false, true, false).is_err());
        assert_eq!(
            choose_from("podman", true, true, false).unwrap(),
            Isolation::Container(Runtime::Podman)
        );
    }
}
