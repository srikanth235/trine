//! Approval, persistence and read-back for web policies. Application names
//! can be reused, so every grant and timed block belongs to an installation.
pub(crate) mod checks;
use crate::{
    engine::{Engine, fail, internal, lock},
    now,
    record::App,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    net::IpAddr,
};
use trine_core::{
    api::{Action, Code, Failure, WebRule},
    filter::FilterPolicy,
    gateway::{CachePolicy, Gateway, IdentityPolicy, Mitigation, Sources},
    https::HttpsPolicy,
    manifest::is_name,
};

type Result<T> = std::result::Result<T, Failure>;
const SECTIONS: [&str; 5] = ["filter", "sources", "identity", "cache", "mitigation"];

fn unique(values: &[String]) -> bool {
    values.iter().collect::<BTreeSet<_>>().len() == values.len()
}

fn network(text: &str) -> bool {
    if let Ok(ip) = text.parse::<IpAddr>() {
        return ip.to_canonical().to_string() == text;
    }
    text.parse::<ipnet::IpNet>().is_ok_and(|n| {
        n.trunc() == n
            && n.to_string() == text
            && n.addr() == n.addr().to_canonical()
            && n.prefix_len() > 0
    })
}

fn decode<'a, T: Deserialize<'a>>(raw: &'a str) -> std::result::Result<T, String> {
    if raw.len() > 8192 || !raw.trim_start().starts_with('{') {
        return Err("Use a JSON object of up to 8192 bytes. Read guide gateway.".into());
    }
    serde_json::from_str(raw).map_err(|_| {
        "Invalid section fields. Read guide gateway. Never pass credentials in a policy.".into()
    })
}

/// The engine parses the same policy at approval and on subsequent restarts.
fn install(
    g: &mut Gateway,
    section: &str,
    text: &str,
    version: u64,
) -> std::result::Result<String, String> {
    let description = match section {
        "filter" => {
            let rules: FilterPolicy = decode(text)?;
            rules.validate()?;
            g.filter = rules;
            "Apply request checks before forwarding. Browser challenges and login limits may interrupt API clients."
        }
        "identity" => {
            let mut policy: IdentityPolicy = decode(text)?;
            if policy.revision != 0
                || !unique(&policy.users)
                || policy.users.len() > 32
                || !policy.users.iter().all(|s| is_name(s))
                || if policy.users.is_empty() {
                    policy.session_minutes != 0
                } else {
                    !(1..=1440).contains(&policy.session_minutes)
                }
            {
                return Err("Give 1 to 32 unique enrolled user names and session_minutes from 1 to 1440. Use {} to remove the MFA gate.".into());
            }
            policy.revision = version;
            g.identity = policy;
            if g.identity.users.is_empty() {
                "Remove gateway authentication. Anyone on an existing route can reach the app login."
            } else {
                "Require HTTPS, a gateway password and an authenticator code. Users without enrolled credentials and plain HTTP clients will lose access. Existing app login still applies."
            }
        }
        "sources" => {
            let policy: Sources = decode(text)?;
            let valid = |list: &[String]| {
                list.len() <= 250
                    && unique(list)
                    && list
                        .iter()
                        .all(|s| s.len() == 2 && s.bytes().all(|c| c.is_ascii_uppercase()))
            };
            if !valid(&policy.allow_countries)
                || !valid(&policy.deny_countries)
                || (!policy.allow_countries.is_empty() && !policy.deny_countries.is_empty())
                || policy.deny.len() > 128
                || !unique(&policy.deny)
                || !policy.deny.iter().all(|s| network(s))
            {
                return Err("Use up to 128 canonical IPs or CIDRs and just one list of uppercase two-letter country codes.".into());
            }
            g.sources = policy;
            "Use the socket peer. A relay or proxy may group visitors. Missing required local reputation or country data closes access. Country allowlists deny unknown locations."
        }
        "cache" => {
            let policy: CachePolicy = decode(text)?;
            if policy.paths.len() > 16
                || !unique(&policy.paths)
                || policy.paths.iter().any(|p| {
                    p.len() > 128
                        || !p.starts_with('/')
                        || !p.ends_with('/')
                        || p.len() < 3
                        || p.contains("//")
                        || p.split('/').any(|s| matches!(s, "." | ".."))
                        || !p
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b"/-._".contains(&c))
                })
                || if policy.paths.is_empty() {
                    policy.seconds != 0
                } else {
                    !(1..=3600).contains(&policy.seconds)
                }
            {
                return Err("Give 1 to 16 static directory prefixes such as /assets/ and seconds from 1 to 3600, or {}.".into());
            }
            g.cache = policy;
            "Reuse public, explicitly cacheable static responses for anonymous visitors only. The app must mark them public."
        }
        "mitigation" => {
            let policy: Mitigation = decode(text)?;
            if policy != Mitigation::default()
                && (!(1..=10000).contains(&policy.per_second)
                    || !(30..=3600).contains(&policy.duration_seconds)
                    || !(60..=86400).contains(&policy.cooldown_seconds))
            {
                return Err("Set per_second from 1 to 10000, duration_seconds from 30 to 3600 and cooldown_seconds from 60 to 86400. Use {} to disarm.".into());
            }
            g.mitigation = policy;
            if g.mitigation.per_second == 0 {
                "Cancel the automatic limit and disarm the response. Manual limits continue."
            } else {
                "After three consecutive high-pressure windows apply this app-wide rate limit automatically without another approval. All clients share it. It expires, then waits through the cooldown. Manual limits still apply."
            }
        }
        _ => {
            return Err(
                "Use filter, identity, sources, cache or mitigation. Read guide gateway.".into(),
            );
        }
    };
    g.versions.insert(section.into(), version);
    Ok(description.into())
}

/// The engine describes the resulting rules independently of the agent's reason.
fn describe(section: &str, g: &Gateway) -> String {
    use trine_core::filter::Bots;
    let mut text = vec![];
    match section {
        "filter"=>{
            let f=&g.filter;
            if f.waf {text.push("Enable the local web application firewall.".into());}
            if f.per_ip>0 {text.push(format!("Limit each IP address to {} requests per second.",f.per_ip));}
            match f.bots {
                Bots::Off=>{},
                Bots::Block=>text.push("Block suspected bots.".into()),
                Bots::Challenge=>text.push("Require a browser check.".into()),
            }
            if let Some(login)=&f.login{
                text.push(format!("After {} failed logins at {} in {} seconds, block that address there for {} seconds.",
                    login.failures,login.path,login.window_seconds,login.ban_seconds));
            }
            if !f.api.is_empty() || !f.endpoints.is_empty(){
                text.push(format!("Apply {} API rules and {} route limits.",f.api.len(),f.endpoints.len()));
            }
        }
        "cache" if g.cache.seconds>0=>text.push(format!("Cache public files under {} for up to {} seconds.",g.cache.paths.join(", "),g.cache.seconds)),
        "identity" if !g.identity.users.is_empty()=>text.push(format!("Only {} may pass the extra login. Sessions last {} minutes.",g.identity.users.join(", "),g.identity.session_minutes)),
        "sources"=>{
            let s=&g.sources;
            if !s.deny.is_empty(){text.push(format!("Deny {} addresses or networks.",s.deny.len()));}
            if s.reputation{text.push("Block addresses on the local reputation list.".into());}
            if !s.allow_countries.is_empty(){text.push(format!("Only allow countries {}.",s.allow_countries.join(", ")));}
            if !s.deny_countries.is_empty(){text.push(format!("Deny countries {}.",s.deny_countries.join(", ")));}
        }
        "mitigation" if g.mitigation.per_second>0=>text.push(format!("Allow an automatic limit of {} requests per second for {} seconds, with a {} second cooldown.",
            g.mitigation.per_second,g.mitigation.duration_seconds,g.mitigation.cooldown_seconds)),
        _=>{}
    }
    if text.is_empty() {
        format!("Remove all {section} rules.")
    } else {
        text.join(" ")
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub(crate) struct Activation {
    pub policy: u64,
    pub started: i64,
    pub until: i64,
    pub cooldown_until: i64,
    pub per_second: u32,
    pub last_window_requests: u64,
}

fn titles(apps: &BTreeMap<String, App>) -> BTreeSet<String> {
    apps.iter()
        .filter(|(_, a)| !a.removed && a.manifest.web.is_some())
        .map(|(name, a)| format!("{name}:{}", a.born))
        .collect()
}
fn hostnames(hosts: &str, valid: &BTreeSet<String>) -> Vec<String> {
    hosts
        .split(',')
        .filter(|s| valid.contains(*s))
        .filter_map(|s| s.split_once(':').map(|(name, _)| name.to_owned()))
        .collect()
}

impl Engine {
    pub(crate) fn gateway(&self, app: &App) -> Result<Gateway> {
        let mut g = Gateway {
            born: app.born,
            revision: app.last,
            running: app.wanted && !app.removed,
            blocks: self.store.blocked_ips(app.born).map_err(internal)?,
            ..Default::default()
        };
        if let Some(version) = self
            .store
            .get(&format!("block_version:{}", app.born))
            .map_err(internal)?
        {
            g.versions.insert(
                "blocks".into(),
                version
                    .parse()
                    .map_err(|_| internal("Unreadable block version.".into()))?,
            );
        }
        if let Some((version, _)) = self.objective(app.born)? {
            g.versions.insert("objective".into(), version);
        }
        for section in SECTIONS {
            let key = format!("gateway:{}:{section}", app.born);
            if let Some(raw) = self.store.get(&key).map_err(internal)? {
                let (version, text): (u64, String) = serde_json::from_str(&raw)
                    .map_err(|_| internal("Unreadable gateway policy.".into()))?;
                install(&mut g, section, &text, version).map_err(internal)?;
            }
        }
        Ok(g)
    }
    fn https_setting(&self) -> Result<Option<(u64, Action)>> {
        self.store
            .get("https")
            .map_err(internal)?
            .map(|s| {
                serde_json::from_str(&s).map_err(|_| internal("Unreadable HTTPS setting.".into()))
            })
            .transpose()
    }
    pub(crate) fn listener(
        &self,
        apps: &BTreeMap<String, App>,
    ) -> Result<(HttpsPolicy, Vec<String>)> {
        if let Some((
            _,
            Action::Https {
                mode,
                port,
                url,
                hosts,
            },
        )) = self.https_setting()?
            && url.as_ref() == Some(&self.config.url)
            && mode != "disabled"
        {
            let policy = HttpsPolicy { mode, port };
            let names = hostnames(hosts.as_deref().unwrap_or_default(), &titles(apps));
            if policy.domains(&self.config, &names).is_ok() {
                return Ok((policy, names));
            }
        }
        Ok((HttpsPolicy::default(), vec![]))
    }
    /// What a linked app can expect of each web app's own address, when that is HTTPS. Over plain
    /// HTTP it leads straight to the app, so there is nothing to say.
    pub(crate) fn https_pages(
        &self,
        apps: &BTreeMap<String, App>,
    ) -> Result<BTreeMap<String, String>> {
        if !self.config.url.starts_with("https://") {
            return Ok(BTreeMap::new());
        }
        let (policy, served) = self.listener(apps)?;
        let page = |name: &String| {
            let url = self.config.app_url(name);
            match policy.mode.as_str() {
                "disabled" => format!(
                    "It can also open `{url}`, where this server finds that name. Check that the server itself can open it."
                ),
                _ if !served.contains(name) => format!(
                    "Trine's HTTPS listener doesn't serve `{url}`, so the app can't open it until the owner adds `{name}`."
                ),
                "production" => {
                    format!("It can also open `{url}`, through Trine's HTTPS listener.")
                }
                mode => format!(
                    "It can also open `{url}`, through Trine's HTTPS listener. That is in `{mode}` mode, so the app has to be told to trust its certificate."
                ),
            }
        };
        Ok(apps
            .iter()
            .filter(|(_, app)| !app.removed && app.manifest.web.is_some())
            .map(|(name, _)| (name.clone(), page(name)))
            .collect())
    }
    pub(crate) fn gateway_effect(&self, action: &Action) -> Result<String> {
        if let Action::Https {
            mode,
            port,
            url,
            hosts,
        } = action
        {
            let policy = HttpsPolicy {
                mode: mode.clone(),
                port: *port,
            };
            let previous = self.https_setting()?.map_or(0, |p| p.0);
            if mode == "disabled" && url.is_none() && hosts.is_none() {
                return Ok(format!(
                    "Close Trine's additional HTTPS listener. Existing connections may finish. Replaces HTTPS setting {previous}."
                ));
            }
            if mode == "disabled" || url.as_ref() != Some(&self.config.url) {
                return fail(
                    Code::Invalid,
                    "For HTTPS, use the configured url from gateway. Omit url and hosts when disabling.",
                );
            }
            let valid = titles(&self.store.apps().map_err(internal)?);
            let names = hostnames(hosts.as_deref().unwrap_or_default(), &valid);
            if !unique(&names) || names.len() != hosts.as_ref().map_or(0, |s| s.split(',').count())
            {
                return fail(
                    Code::Invalid,
                    "Pass only exact, distinct comma-separated TLS host entries listed by gateway.",
                );
            }
            let domains = match policy.domains(&self.config, &names) {
                Ok(v) => v,
                Err(e) => return fail(Code::Invalid, e),
            };
            let scope = if mode == "local" {
                "Loopback only with a locally provisioned certificate."
            } else {
                "Listen on all IPv4 interfaces. This may expose the dashboard and selected apps. Submit the names to Let's Encrypt. Production names can appear in public certificate logs. Forward TCP 443 to this port."
            };
            return Ok(format!(
                "Enable {mode} HTTPS on port {port} for {}. {scope} Replaces HTTPS setting {previous}.",
                domains.join(", ")
            ));
        }
        let name = action.app().unwrap_or_default();
        let record = self.present(name)?;
        if record.removed || record.manifest.web.is_none() {
            return fail(Code::Invalid, "Choose an installed web app.");
        }
        let mut current = self.gateway(&record)?;
        match action {
            Action::WebPolicy {
                section,
                policy,
                version,
                ..
            } => {
                let prior = current.versions.get(section).copied().unwrap_or_default();
                if version.unwrap_or_default() != prior {
                    return fail(
                        Code::Conflict,
                        "Read gateway and send the current section version. Preserve other rules within this section.",
                    );
                }
                let note = match install(&mut current, section, policy, 0) {
                    Ok(s) => s,
                    Err(e) => return fail(Code::Invalid, e),
                };
                if section == "identity"
                    && !current.identity.users.is_empty()
                    && (!self.config.url.starts_with("https://")
                        || !self.config.listen.ip().is_loopback())
                {
                    return fail(
                        Code::Invalid,
                        "Configure an HTTPS url and loopback HTTP listener first. Then configure HTTPS and enroll gateway users privately.",
                    );
                }
                let public = serde_json::to_string(
                    &serde_json::from_str::<Value>(policy)
                        .map_err(|_| internal("Malformed web policy.".into()))?,
                )
                .map_err(|e| internal(e.to_string()))?;
                Ok(format!(
                    "Replace {section} rules (version {prior}) for {name} revision {}. {} Omitted rules in this section will be removed. {note} Exact settings {public}.",
                    record.last,
                    describe(section, &current)
                ))
            }
            Action::BlockIp { address, until, .. } => {
                if !network(address)
                    || (*until != 0 && (*until <= now() || *until > now() + 30 * 86400))
                {
                    return fail(
                        Code::Invalid,
                        "Use a canonical source address or CIDR and an expiry within 30 days. Zero removes a timed block.",
                    );
                }
                let was = current.blocks.get(address).copied().unwrap_or_default();
                if *until == 0 && was == 0 {
                    return fail(Code::Invalid, "This timed block is not active.");
                }
                if was == 0 && current.blocks.len() >= 64 {
                    return fail(
                        Code::Invalid,
                        "At most 64 timed IP blocks are allowed per app.",
                    );
                }
                let decision = if *until == 0 {
                    format!("Remove the timed block on {address}")
                } else {
                    format!(
                        "Block {address} until {} ({until})",
                        crate::text::time(*until)
                    )
                };
                Ok(format!(
                    "{decision} for {name} revision {}. Previous expiry {was}. This covers all clients sharing that socket address, including proxies.",
                    record.last
                ))
            }
            _ => unreachable!(),
        }
    }
    pub(crate) fn activations(&self, born: u64) -> Result<Vec<Activation>> {
        self.store
            .get(&format!("responses:{born}"))
            .map_err(internal)?
            .map(|s| {
                serde_json::from_str(&s)
                    .map_err(|_| internal("Unreadable mitigation history.".into()))
            })
            .transpose()
            .map(Option::unwrap_or_default)
    }
    pub(crate) fn combine_limits(&self, g: &Gateway, rule: &mut WebRule) -> Result<()> {
        if let Some(version) = g.versions.get("mitigation")
            && g.mitigation.per_second > 0
            && let Some(event) = self.activations(g.born)?.into_iter().next()
            && event.policy == *version
            && event.until > now()
            && (rule.per_second == 0 || event.per_second < rule.per_second)
        {
            rule.per_second = event.per_second;
            rule.limit_until = event.until;
        }
        Ok(())
    }
    pub(crate) fn gateway_report(&self, selected: Option<&str>) -> Result<Value> {
        let apps = self.store.apps().map_err(internal)?;
        if let Some(name) = selected {
            self.present(name)?;
        }
        let (policy, hosts) = self.listener(&apps)?;
        let (at, runtime) = lock(&self.traffic).runtime();
        let mut policies = serde_json::Map::new();
        for (name, record) in &apps {
            if selected.is_some_and(|n| n != name)
                || record.removed
                || record.manifest.web.is_none()
            {
                continue;
            }
            let g = self.gateway(record)?;
            let mut rule = self.web_rule(g.born)?;
            self.combine_limits(&g, &mut rule)?;
            let mut data = json!(g);
            if let Some(identity) = data["identity"].as_object_mut() {
                identity.remove("revision");
            }
            data["web_rule"] = json!(rule);
            data["activations"] = json!(self.activations(g.born)?);
            data["observed"] = runtime["apps"][name].clone();
            data["check"] = json!(checks::check(name, &g, at, &runtime));
            policies.insert(name.clone(), data);
        }
        Ok(
            json!({"now":now(),"simulated":self.simulated,"apps":policies,"sample_at":at,
            "stale":at.is_none_or(|t|now()-t>6),"https":{"url":self.config.url,"eligible_hosts":titles(&apps),
            "setting":self.https_setting()?.map(|(_,a)|a),"effective":policy,"app_names":hosts,"observed":runtime["https"]},
            "datasets":runtime["datasets"],"scope":"Direct socket peers only. Proxies and iroh connections can share one address. Policies apply to new requests. Check observed versions after propagation. Read guide gateway."}),
        )
    }
}
