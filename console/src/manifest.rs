use serde::{Deserialize, Serialize};
use std::{collections::HashSet, fs, io};

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Profile {
    Zola,
    Forgejo,
    Stalwart,
    Miniflux,
    #[serde(rename = "opencode")]
    OpenCode,
}

impl Profile {
    pub fn name(self) -> &'static str {
        match self {
            Self::Zola => "Zola",
            Self::Forgejo => "Forgejo",
            Self::Stalwart => "Stalwart",
            Self::Miniflux => "Miniflux",
            Self::OpenCode => "OpenCode",
        }
    }
    pub fn default_ram(self) -> u32 {
        match self {
            Self::Zola => 128,
            Self::Forgejo => 384,
            Self::Stalwart => 512,
            Self::Miniflux => 320,
            Self::OpenCode => 640,
        }
    }
    pub fn bundle(self) -> &'static str {
        match self {
            Self::Zola => "bundle",
            Self::Forgejo => "forgejo",
            Self::Stalwart => "stalwart",
            Self::Miniflux => "miniflux",
            Self::OpenCode => "opencode",
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct App {
    pub id: u8,
    pub name: String,
    pub profile: Profile,
    pub version: String,
    pub guest_mib: u32,
    pub limit_mib: u32,
    #[serde(default = "normal_weight")]
    pub weight: u16,
    #[serde(default)]
    pub archived: bool,
    pub disk_mib: u32,
    pub autostart: bool,
    pub restart: bool,
    pub backup: bool,
    pub image_sha256: String,
    pub worker_sha256: String,
    #[serde(default)]
    pub packaged: bool,
}
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Backups {
    pub daily: String,
    pub keep: u8,
    pub reserve_mib: u32,
}
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub version: u8,
    pub apps: Vec<App>,
    pub backups: Backups,
}
/// Memory the apps that start at boot may be promised together.
pub const BOOT_BUDGET_MIB: u32 = 3072;
fn normal_weight() -> u16 {
    100
}
impl Manifest {
    pub fn load() -> io::Result<Self> {
        Self::parse(&fs::read_to_string("/etc/trine/trine.toml")?).map_err(io::Error::other)
    }
    pub fn app(&self, id: u8) -> Option<&App> {
        self.apps.iter().find(|a| a.id == id)
    }
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.len() > 65536 {
            return Err("manifest exceeds 64 KiB".into());
        }
        let m: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        if m.version != 1 || m.apps.is_empty() || m.apps.len() > 16 {
            return Err("expected version 1 and 1–16 applications".into());
        }
        let b = &m.backups;
        let valid_time = b.daily.split_once(':').is_some_and(|(h, m)| {
            h.len() == 2
                && m.len() == 2
                && h.bytes().chain(m.bytes()).all(|x| x.is_ascii_digit())
                && h < "24"
                && m < "60"
        });
        if !valid_time || !(1..=30).contains(&b.keep) || !(1024..=131072).contains(&b.reserve_mib) {
            return Err("invalid daily time, retention or disk reserve".into());
        }
        let mut ids = HashSet::new();
        let mut names = HashSet::new();
        for a in &m.apps {
            let label = &a.name;
            if !super::valid(a.id) || !ids.insert(a.id) || !names.insert(label.to_lowercase()) {
                return Err(format!("duplicate app or invalid slot {}", a.id));
            }
            if label.trim() != label
                || !(1..=36).contains(&label.chars().count())
                || label.chars().any(char::is_control)
                || a.version.len() > 48
                || a.version.is_empty()
                || !a
                    .version
                    .bytes()
                    .all(|v| v.is_ascii_alphanumeric() || b".-+".contains(&v))
            {
                return Err(format!("invalid name or version in slot {}", a.id));
            }
            if !matches!(a.weight, 25 | 100 | 400)
                || (a.archived
                    && (a.id <= 5 || a.profile != Profile::Zola || a.autostart || a.restart))
            {
                return Err("invalid priority or archive policy".into());
            }
            let expected = match a.profile {
                Profile::Zola => 16,
                Profile::Forgejo => 1024,
                Profile::Stalwart => 768,
                Profile::Miniflux => 1024,
                Profile::OpenCode => 2048,
            };
            if a.profile == Profile::OpenCode && (a.id != 6 || !a.packaged || a.limit_mib < 768) {
                return Err("OpenCode needs the pinned VM 6 package and at least 768 MiB".into());
            }
            if a.profile == Profile::Miniflux && (a.id != 5 || !a.packaged || a.limit_mib < 448) {
                return Err(
                    "Miniflux requires the pinned private VM 5 profile and at least 448 MiB".into(),
                );
            }
            if a.guest_mib != a.profile.default_ram()
                || a.disk_mib != expected
                || !(a.guest_mib + 32..=1536).contains(&a.limit_mib)
            {
                return Err(format!("unsupported resource settings in slot {}", a.id));
            }
            for sum in [&a.image_sha256, &a.worker_sha256] {
                if sum.len() != 64
                    || !sum
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                {
                    return Err(format!("invalid digest in slot {}", a.id));
                }
            }
        }
        if m.apps
            .iter()
            .filter(|a| a.autostart)
            .map(|a| a.limit_mib)
            .sum::<u32>()
            > BOOT_BUDGET_MIB
        {
            return Err(format!(
                "autostart budgets exceed {BOOT_BUDGET_MIB} MiB on this Pi"
            ));
        }
        Ok(m)
    }
}
impl App {
    pub fn bundle_dir(&self) -> String {
        if self.packaged {
            format!("releases/{}", self.image_sha256)
        } else {
            self.profile.bundle().into()
        }
    }
    pub fn drop_in(&self) -> String {
        let name = self.bundle_dir();
        let restart = if self.restart { "always" } else { "no" };
        let cap = self.limit_mib;
        let weight = self.weight;
        let low = if weight == 400 { self.guest_mib / 2 } else { 0 };
        let blocked = if self.archived {
            "RefuseManualStart=yes\n"
        } else {
            ""
        };
        format!(
            "[Unit]\nStartLimitIntervalSec=180\nStartLimitBurst=4\nConditionPathExists=!/var/lib/trine-control/paused/{}\n{blocked}[Service]\nWorkingDirectory=/opt/trine/{name}\nExecStartPre=/usr/bin/grep -qw memory /sys/fs/cgroup/cgroup.controllers\nExecStart=\nExecStart=/opt/trine/{name}/worker\nMemoryAccounting=yes\nCPUWeight={weight}\nMemoryLow={low}M\nMemoryMax={cap}M\nMemorySwapMax=0\nRestart={restart}\nRestartSec=5s\nTimeoutStopSec=35s\nExecStop=/opt/trine/trine-manifest shutdown %i\n",
            self.id
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    const REAL: &str = include_str!("../autonomy/trine.toml");
    #[test]
    fn native_feed_profile() {
        let input = include_str!("../autonomy/installed.toml");
        let p = Manifest::parse(input).unwrap();
        let a = p.app(5).unwrap();
        assert_eq!(a.profile, Profile::Miniflux);
        assert!(a.autostart && a.backup && a.restart);
        assert!(Manifest::parse(&input.replace("id = 5", "id = 6")).is_err());
        assert!(Manifest::parse(&input.replace("limit_mib = 512", "limit_mib = 416")).is_err());
    }
    #[test]
    fn agent_profile() {
        let text = include_str!("../autonomy/installed.toml");
        let p = Manifest::parse(text).unwrap();
        assert_eq!(p.app(6).unwrap().profile, Profile::OpenCode);
        assert!(Manifest::parse(&text.replace("id = 6\n", "id = 7\n")).is_err());
        assert!(Manifest::parse(&text.replace("limit_mib = 896", "limit_mib = 700")).is_err());
    }
    #[test]
    fn valid_priorities() {
        let text = include_str!("../autonomy/installed.toml");
        let high = text.replacen("id = 1", "id = 1\nweight = 400", 1);
        assert!(
            Manifest::parse(&high)
                .unwrap()
                .app(1)
                .unwrap()
                .drop_in()
                .contains("MemoryLow=64M")
        );
        assert!(Manifest::parse(&high.replace("400\n", "500\n")).is_err());
        assert!(Manifest::parse(&high.replace("weight = 400", "archived = true")).is_err());
    }
    #[test]
    fn render_policy() {
        let p = Manifest::parse(REAL).unwrap();
        assert_eq!(p.apps.len(), 4);
        assert!(p.app(3).unwrap().drop_in().contains("MemoryMax=512M"));
        assert_eq!(p.app(4).unwrap().profile, Profile::Stalwart);
        let changed = REAL
            .replace("restart = true", "restart = false")
            .replace("limit_mib = 192", "limit_mib = 208");
        let out = Manifest::parse(&changed).unwrap().app(1).unwrap().drop_in();
        assert!(out.contains("Restart=no") && out.contains("MemoryMax=208M"));
    }
    #[test]
    fn rejects_invalid_before_rendering() {
        for (from, to) in [
            ("id = 2", "id = 1"),
            ("id = 2", "id = 17"),
            ("Preview", "whitefield BLOG"),
            ("03:30", "99:30"),
            ("03:30", "00:60"),
            ("keep = 7", "keep = 0"),
            ("disk_mib = 16", "disk_mib = 17"),
            ("guest_mib = 128", "guest_mib = 96"),
            ("limit_mib = 192", "limit_mib = 128"),
            ("limit_mib = 192", "limit_mib = 1536"),
            ("profile = \"zola\"", "profile = \"../../etc\""),
            ("version = 1", "version = 2"),
            ("keep = 7", "keep = 7\nexec = \"shell\""),
        ] {
            assert!(
                Manifest::parse(&REAL.replace(from, to)).is_err(),
                "{from} -> {to}"
            );
        }
    }
}
