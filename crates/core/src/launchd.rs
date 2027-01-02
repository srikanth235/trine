//! Jobs of launchd, which runs a Mac's programs as systemd does on Linux.
use std::{fmt::Write, fs, path::Path, process::Command};

/// Something to run once, now.
pub struct Job<'a> {
    pub label: &'a str,
    pub run: &'a [&'a str],
    /// Root without one.
    pub user: Option<&'a str>,
    pub env: &'a [(&'a str, &'a str)],
    /// What it says is added to this file.
    pub log: &'a str,
    /// The seconds it has to end when asked.
    pub patience: u32,
}
fn escaped(text: &str) -> String {
    let text = text.replace('&', "&amp;");
    text.replace('<', "&lt;").replace('>', "&gt;")
}
impl Job<'_> {
    fn text(&self) -> String {
        let string = |text: &str| format!("<string>{}</string>", escaped(text));
        let mut text = String::from(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>RunAtLoad</key><true/>
<key>ProcessType</key><string>Interactive</string>
<key>SoftResourceLimits</key><dict><key>NumberOfFiles</key><integer>4096</integer></dict>
"#,
        );
        let mut add = |key: &str, value: String| {
            writeln!(text, "<key>{key}</key>{value}").expect("text takes all");
        };
        add("Label", string(self.label));
        let run: String = self.run.iter().map(|arg| string(arg)).collect();
        add("ProgramArguments", format!("<array>{run}</array>"));
        if let Some(user) = self.user {
            add("UserName", string(user));
        }
        let env = self.env.iter();
        let env: String = env
            .map(|(name, value)| format!("<key>{}</key>{}", escaped(name), string(value)))
            .collect();
        add("EnvironmentVariables", format!("<dict>{env}</dict>"));
        add("StandardOutPath", string(self.log));
        add("StandardErrorPath", string(self.log));
        add(
            "ExitTimeOut",
            format!("<integer>{}</integer>", self.patience),
        );
        text + "</dict></plist>\n"
    }
    /// Starts it in `domain`: `system`, or `gui/` and the number of a user who is signed in. Its
    /// file isn't where launchd looks when the Mac starts, so it is gone then.
    pub fn start(&self, domain: &str, jobs: &Path) -> Result<(), String> {
        let file = jobs.join(format!("{}.plist", self.label));
        fs::write(&file, self.text()).map_err(|e| format!("{}: {e}", file.display()))?;
        launchctl(&["bootstrap", domain, &file.to_string_lossy()]).map(drop)
    }
}
/// Asks it to end and forgets it. It may take longer to end than this does.
pub fn stop(domain: &str, label: &str) -> Result<(), String> {
    launchctl(&["bootout", &format!("{domain}/{label}")]).map(drop)
}
pub fn runs(domain: &str, label: &str) -> bool {
    launchctl(&["print", &format!("{domain}/{label}")]).is_ok_and(|said| running(&said))
}
/// The job's own state comes before that of anything it has.
fn running(said: &str) -> bool {
    let state = said.lines().find_map(|l| l.trim().strip_prefix("state = "));
    matches!(state, Some("running" | "spawn scheduled"))
}
pub fn exists(domain: &str) -> bool {
    launchctl(&["print", domain]).is_ok()
}
fn launchctl(args: &[&str]) -> Result<String, String> {
    let out = Command::new("/bin/launchctl").args(args).output();
    let out = out.map_err(|e| format!("launchctl: {e}"))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let why = String::from_utf8_lossy(&out.stderr);
    Err(format!("launchctl {}: {}", args[0], why.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_says_what_to_run() {
        let job = Job {
            label: "trine.wake",
            run: &["/usr/local/bin/trine", "woken", r#"{"prompt":"a < b & c"}"#],
            user: Some("ann"),
            env: &[("HOME", "/Users/ann")],
            log: "/var/log/trine/wake.log",
            patience: 10,
        };
        let text = job.text();
        for part in [
            "<key>Label</key><string>trine.wake</string>",
            "<string>woken</string><string>{\"prompt\":\"a &lt; b &amp; c\"}</string></array>",
            "<key>UserName</key><string>ann</string>",
            "<dict><key>HOME</key><string>/Users/ann</string></dict>",
            "<key>ExitTimeOut</key><integer>10</integer>",
        ] {
            assert!(text.contains(part), "{part} in {text}");
        }
    }
    #[test]
    fn what_launchd_says() {
        let said = |state: &str| {
            format!(
                "system/trine.web = {{\n\tactive count = 1\n\tstate = {state}\n\n\tresource coalition = {{\n\t\tstate = active\n\t}}\n}}\n"
            )
        };
        assert!(running(&said("running")));
        assert!(!running(&said("not running")) && !running(""));
    }
}
