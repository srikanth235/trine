//! Owner approvals are independent of gateway logins. Only the engine opens
//! its private SQLite database. All mutations are serialized with access changes.
use crate::{
    auth,
    engine::{Answer, Engine, fail, internal},
    now,
};
use data_encoding::BASE32_NOPAD;
use qrcodegen::{QrCode, QrCodeEcc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use totp_rs::{Algorithm, TOTP};
use trine_core::api::{Code, Failure, Reply};

const KEY: &str = "owner_factor";

#[derive(Default, Serialize, Deserialize)]
struct Factor {
    seed: Option<[u8; 20]>,
    pending: Option<([u8; 20], i64)>,
    last_step: u64,
    failures: u32,
    retry: i64,
    recovery: Vec<String>,
}

fn enrollment_uri(server: &str, key: &str) -> Result<String, Failure> {
    let server = url::Url::parse(server).map_err(|_| internal("Invalid dashboard URL.".into()))?;
    let host = server
        .host_str()
        .ok_or_else(|| internal("Dashboard URL has no host.".into()))?;
    let label: String = url::form_urlencoded::byte_serialize(host.as_bytes()).collect();
    Ok(format!(
        "otpauth://totp/Trine:{label}?secret={key}&issuer=Trine&digits=6&period=30&algorithm=SHA1"
    ))
}

fn step(seed: &[u8; 20], code: &str, at: i64, used: u64) -> Option<u64> {
    if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let otp = TOTP::new(Algorithm::SHA1, 6, 0, 30, seed.to_vec()).ok()?;
    let now = u64::try_from(at).ok()? / 30;
    (now.saturating_sub(1)..=now + 1)
        .rev()
        .find(|s| *s > used && otp.check(code, s * 30))
}

/// For a camera: rows of `1` for dark and `0` for light, with the margin that it needs.
pub(crate) fn qr(text: &str) -> Result<Vec<String>, Failure> {
    let qr = QrCode::encode_text(text, QrCodeEcc::Medium)
        .map_err(|_| internal("That is too long for a QR code.".into()))?;
    let side = -4..qr.size() + 4;
    let cell = |x, y| if qr.get_module(x, y) { '1' } else { '0' };
    let row = |y| side.clone().map(|x| cell(x, y)).collect();
    Ok(side.clone().map(row).collect())
}

impl Factor {
    fn validate(&mut self, code: &str, at: i64, enrolling: bool) -> bool {
        if self.retry > at {
            return false;
        }
        let seed = if enrolling {
            self.pending
                .filter(|(_, until)| at < *until)
                .map(|(seed, _)| seed)
        } else {
            self.seed
        };
        let last = if enrolling { 0 } else { self.last_step };
        if let Some(s) = seed.and_then(|s| step(&s, code, at, last)) {
            self.last_step = s;
        } else if !enrolling
            && self.seed.is_some()
            && let Some(index) = self
                .recovery
                .iter()
                .position(|d| auth::same(d, &auth::hash(code)))
        {
            self.recovery.swap_remove(index);
        } else {
            self.failures = self.failures.saturating_add(1);
            if self.failures >= 5 {
                self.retry = at + (30 << (self.failures - 5).min(5));
            }
            return false;
        }
        self.failures = 0;
        self.retry = 0;
        true
    }
}

impl Engine {
    fn factor(&self) -> Result<Factor, Failure> {
        self.store
            .get(KEY)
            .map_err(internal)?
            .map(|s| {
                serde_json::from_str(&s)
                    .map_err(|_| internal("Owner authentication state unreadable.".into()))
            })
            .unwrap_or_else(|| Ok(Factor::default()))
    }

    fn save_factor(&self, f: &Factor) -> Result<(), Failure> {
        let data = serde_json::to_string(f)
            .map_err(|_| internal("Cannot save owner authentication.".into()))?;
        self.store.set(KEY, Some(&data)).map_err(internal)
    }

    pub(crate) fn factor_enabled(&self) -> Result<bool, Failure> {
        Ok(self.factor()?.seed.is_some())
    }

    fn verify_factor(&self, f: &mut Factor, code: &str, enrolling: bool) -> Result<(), Failure> {
        if code.trim().is_empty() {
            let message = if enrolling {
                "Enter the 6-digit code from your authenticator."
            } else {
                "Enter a 6-digit authenticator code or recovery code."
            };
            return fail(Code::Invalid, message);
        }
        // Commit consumption before starting any work. An interrupted approval
        // can require a fresh code but cannot make a consumed step valid again.
        if !f.validate(code, now(), enrolling) {
            self.save_factor(f)?;
            eprintln!(
                "Owner verification refused. Failed attempts: {}",
                f.failures
            );
            return fail(
                Code::Invalid,
                "Code unavailable, expired or already used. Wait for a fresh code. Repeated failures pause verification.",
            );
        }
        self.save_factor(f)
    }

    pub(crate) fn verify_owner_code(&self, code: Option<&str>) -> Result<(), Failure> {
        self.verify_factor(&mut self.factor()?, code.unwrap_or_default(), false)
    }

    pub(crate) fn owner_factor(&self, mode: &str, password: &str, code: &str, from: u32) -> Answer {
        let mut f = self.factor()?;
        if mode == "status" {
            return Ok(Reply::Report {
                data: json!({"enabled":f.seed.is_some(),"remaining":f.recovery.len(),"retry":f.retry}),
            });
        }
        if !self
            .attempts
            .attempt(from, || auth::is_password(&self.store, password))
            .or_else(|why| fail(Code::Invalid, why))?
        {
            return fail(Code::Invalid, "Check your owner password.");
        }
        match mode {
            "setup" if f.seed.is_none() => {
                let seed = auth::random::<20>().map_err(internal)?;
                let key = BASE32_NOPAD.encode(&seed);
                let uri = enrollment_uri(&self.config().url(), &key)?;
                let rows = qr(&uri)?;
                f.pending = Some((seed, now() + 600));
                self.save_factor(&f)?;
                Ok(Reply::Report {
                    data: json!({"key":key,"uri":uri,"qr":rows}),
                })
            }
            "enable" if f.seed.is_none() => {
                self.verify_factor(&mut f, code, true)?;
                f.seed = f.pending.take().map(|(s, _)| s);
                let codes: Vec<_> = (0..8)
                    .map(|_| auth::random_text(24))
                    .collect::<Result<_, _>>()
                    .map_err(internal)?;
                f.recovery = codes.iter().map(|c| auth::hash(c)).collect();
                self.save_factor(&f)?;
                Ok(Reply::Report {
                    data: json!({"recovery":codes}),
                })
            }
            "disable" if f.seed.is_some() => {
                self.verify_factor(&mut f, code, false)?;
                self.store.set(KEY, None).map_err(internal)?;
                Ok(Reply::Done)
            }
            _ => fail(
                Code::Invalid,
                "Check the owner authenticator settings before continuing.",
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::Home;
    use trine_core::api::{Action, Request, State};

    #[test]
    fn setup_returns_the_enrollment_uri_with_the_manual_key() {
        let home = Home::new();
        auth::set_password(&home.engine.store, "test").unwrap();
        let reply = home.engine.owner_factor("setup", "test", "", 1).unwrap();
        let Reply::Report { data } = reply else {
            panic!("expected enrollment details");
        };
        let key = data["key"].as_str().unwrap();
        assert_eq!(BASE32_NOPAD.decode(key.as_bytes()).unwrap().len(), 20);
        assert_eq!(
            data["uri"],
            format!(
                "otpauth://totp/Trine:localhost?secret={key}&issuer=Trine&digits=6&period=30&algorithm=SHA1"
            )
        );
        assert!(!data["qr"].as_array().unwrap().is_empty());
    }

    #[test]
    fn account_label_uses_only_the_encoded_host() {
        for (server, label) in [
            ("http://localhost:17474", "localhost"),
            ("https://my-server.local:443", "my-server.local"),
            ("http://[::1]:7474", "%5B%3A%3A1%5D"),
        ] {
            let uri = enrollment_uri(server, "TEST").unwrap();
            assert!(uri.starts_with(&format!("otpauth://totp/Trine:{label}?")));
        }
    }

    #[test]
    fn missing_owner_codes_leave_the_change_waiting_and_preserve_the_retry_budget() {
        let home = Home::new();
        home.engine
            .save_factor(&Factor {
                seed: Some([1; 20]),
                failures: 4,
                recovery: vec![auth::hash("recovery")],
                ..Default::default()
            })
            .unwrap();
        let change = home.agent_does(Action::ImagePolicy {
            mode: "pinned".into(),
        });
        let approve = |code: Option<&str>| {
            home.owner(Request::Approve {
                signed: None,
                id: change.id,
                digest: Some(change.preview.review.as_ref().unwrap().digest.clone()),
                owner_code: code.map(String::from),
                allows: None,
                confirm_text: None,
                secrets: Default::default(),
            })
        };
        for code in [None, Some(""), Some("  ")] {
            let Reply::Error(error) = approve(code) else {
                panic!("approval requires a code");
            };
            assert_eq!(error.code, Code::Invalid);
            assert_eq!(
                error.message,
                "Enter a 6-digit authenticator code or recovery code."
            );
            let factor = home.engine.factor().unwrap();
            assert_eq!((factor.failures, factor.retry), (4, 0));
        }
        let Reply::Change(current) = home.owner(Request::Change { id: change.id }) else {
            panic!("missing change");
        };
        assert_eq!(current.state, State::Waiting);
        let Reply::Change(done) = approve(Some("recovery")) else {
            panic!("a valid recovery code should still work");
        };
        assert_eq!(done.state, State::Done);
    }

    #[test]
    fn accepts_adjacent_steps_once_and_locks_after_five_failures() {
        let seed = *b"12345678901234567890";
        // RFC 6238 at 59 seconds, truncated to six digits.
        for t in [29, 59, 89] {
            assert_eq!(step(&seed, "287082", t, 0), Some(1));
        }
        assert_eq!(step(&seed, "287082", 90, 0), None);
        let mut f = Factor {
            seed: Some(seed),
            recovery: vec![auth::hash("one-time")],
            ..Default::default()
        };
        assert!(f.validate("287082", 59, false));
        let mut f: Factor = serde_json::from_str(&serde_json::to_string(&f).unwrap()).unwrap();
        assert!(!f.validate("287082", 59, false));
        for _ in 0..4 {
            assert!(!f.validate("wrong", 59, false));
        }
        assert!(!f.validate("one-time", 60, false));
        assert!(f.validate("one-time", 90, false));
        assert!(!f.validate("one-time", 91, false));
    }
}
