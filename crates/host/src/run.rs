//! Running the system's own programs.
use std::{
    io::{self, Read},
    os::{fd::AsRawFd, unix::process::CommandExt},
    process::{Child, Command, Output, Stdio},
    time::{Duration, Instant},
};
use trine_core::host::Result;

/// Runs a program to its end and returns what it printed.
pub fn run(program: &str, args: &[&str]) -> Result<String> {
    checked(program, run_any(program, args)?)
}
fn checked(program: &str, (code, out, error): (Option<i32>, String, String)) -> Result<String> {
    if code == Some(0) {
        Ok(out)
    } else {
        Err(format!("{program} failed: {}", error.trim()))
    }
}
/// Like [`run`], for programs whose exit code says more than yes or no.
pub fn run_any(program: &str, args: &[&str]) -> Result<(Option<i32>, String, String)> {
    let output = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| missing(program, e))?;
    Ok(text(output))
}

fn text(output: Output) -> (Option<i32>, String, String) {
    let text = |bytes| String::from_utf8_lossy(bytes).into_owned();
    (
        output.status.code(),
        text(&output.stdout),
        text(&output.stderr),
    )
}

/// Small, read-only queries. Never interrupt work that modifies an app or its data.
pub fn probe(program: &str, args: &[&str]) -> Result<String> {
    checked(program, probe_any(program, args)?)
}
pub fn probe_any(program: &str, args: &[&str]) -> Result<(Option<i32>, String, String)> {
    bounded(program, args, Duration::from_secs(5)).map(text)
}

/// Readiness combines multiple local checks. Leave time to deliver the
/// other measurements even when one runtime or device query stalls.
pub(crate) fn readiness_probe(program: &str, args: &[&str]) -> Result<String> {
    checked(
        program,
        text(bounded(program, args, Duration::from_secs(1))?),
    )
}

fn bounded(program: &str, args: &[&str], limit: Duration) -> Result<Output> {
    let deadline = Instant::now() + limit;
    let mut child = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| missing(program, e))?;
    collect(&mut child, deadline).map_err(|why| {
        // SAFETY: the child leads a new group. It hasn't been reaped on any
        // error path, so its ID cannot be reused. Helpers may still hold pipes.
        unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL) };
        let _ = child.wait();
        format!("{program} query {why}.")
    })
}

fn collect(child: &mut Child, deadline: Instant) -> std::result::Result<Output, &'static str> {
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let watch = |fd| libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let mut fds = [watch(stdout.as_raw_fd()), watch(stderr.as_raw_fd())];
    let streams: [&mut dyn Read; 2] = [&mut stdout, &mut stderr];
    let mut data = [Vec::new(), Vec::new()];
    let mut buf = [0; 8192];
    loop {
        let Some(left) = deadline.checked_duration_since(Instant::now()) else {
            return Err("timed out");
        };
        if fds.iter().all(|p| p.fd < 0) {
            if let Some(status) = child.try_wait().map_err(|_| "failed")? {
                let [stdout, stderr] = data;
                return Ok(Output {
                    status,
                    stdout,
                    stderr,
                });
            }
            // A helper can also close its output and then stall.
            std::thread::sleep(Duration::from_millis(1));
            continue;
        }
        // SAFETY: poll borrows exactly the two live entries for this call.
        // No other reader can consume bytes between poll and read.
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), 2, left.as_millis() as i32 + 1) };
        if ready < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err("failed");
        }
        for (i, p) in fds.iter_mut().enumerate() {
            if p.revents == 0 {
                continue;
            }
            match streams[i].read(&mut buf) {
                Ok(0) => p.fd = -1,
                Ok(n) if data[i].len() + n <= 256 * 1024 => data[i].extend_from_slice(&buf[..n]),
                Ok(_) => return Err("returned too much output"),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
                Err(_) => return Err("failed"),
            }
        }
    }
}
pub fn missing(program: &str, error: io::Error) -> String {
    if error.kind() != io::ErrorKind::NotFound {
        return format!("{program} could not run: {error}");
    }
    let package = match program {
        "mksquashfs" => "squashfs-tools (4.5 or newer)",
        "mkfs.ext4" | "e2fsck" | "resize2fs" => "e2fsprogs",
        other => other,
    };
    format!("{program} isn't here. Install {package} on this box.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_query_keeps_both_streams_and_the_exit_status() {
        let (status, out, err) =
            probe_any("sh", &["-c", "printf answer; printf why >&2; exit 3"]).unwrap();
        assert_eq!(
            (status, out.as_str(), err.as_str()),
            (Some(3), "answer", "why")
        );
    }

    #[test]
    fn stalled_readiness_helpers_do_not_spend_the_longer_operation_deadline() {
        let start = Instant::now();
        let error = readiness_probe("sh", &["-c", "exec sleep 15"]).unwrap_err();
        assert!(error.contains("timed out"), "{error}");
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_query_bounds_both_streams_even_when_one_never_ends() {
        for command in ["yes", "yes >&2"] {
            let error = probe("sh", &["-c", command]).unwrap_err();
            assert!(error.contains("too much output"), "{error}");
        }
    }

    #[test]
    fn a_stalled_query_or_inherited_pipe_cannot_hold_up_a_watch() {
        for command in [
            "exec sleep 20",
            "sleep 20 & exit 0",
            "exec >&- 2>&-; exec sleep 20",
        ] {
            let start = Instant::now();
            let error = bounded("sh", &["-c", command], Duration::from_millis(100)).unwrap_err();
            assert!(error.contains("timed out"), "{error}");
            assert!(start.elapsed() < Duration::from_secs(5));
        }
    }
}
