//! Owner-facing observations. Only copy public fields. App records also hold credentials.
use crate::{
    catalog,
    engine::{Answer, Engine, internal, place},
    now,
    record::App,
};
use serde_json::{Value, json};
use trine_core::{
    api::{Action, Actor, Failure, Reply, Request, State, Usage},
    manifest::Image,
};

fn free(u: Usage) -> u64 {
    u.total_mib.saturating_sub(u.used_mib)
}

/// Estimate only over a recent interval on a disk of the same size.
/// A revision boundary can replace the app or restore older data.
fn disk_trend(live: &Value, history: &[Value], app: Option<&str>) -> Option<Value> {
    let read = |row: &Value| -> Option<Usage> {
        let data = if let Some(name) = app {
            let data = &row["apps"][name];
            if data["revision"].as_u64()? != live["apps"][name]["revision"].as_u64()? {
                return None;
            }
            data
        } else {
            row
        };
        serde_json::from_value(data["disk"].clone()).ok()
    };
    let current = read(live)?;
    let at = live["at"].as_i64()?;
    let mut prior = None;
    for row in history {
        let Some(disk) = read(row) else { break };
        let seconds = at.checked_sub(row["at"].as_i64()?)?;
        if disk.total_mib != current.total_mib || !(0..=14400).contains(&seconds) {
            break;
        }
        if seconds >= 3600 {
            prior = Some((seconds, disk.used_mib));
        }
    }
    let (seconds, used) = prior?;
    let increase = current.used_mib.saturating_sub(used);
    let estimate = free(current)
        .saturating_mul(seconds as u64)
        .checked_div(increase);
    Some(
        json!({"seconds":seconds,"from_used_mib":used,"used_mib":current.used_mib,
        "free_mib":free(current),"seconds_to_full_at_net_growth":estimate}),
    )
}

fn compare(data: &mut Value, record: &App, items: &[(trine_core::manifest::Manifest, String)]) {
    let m = &record.manifest;
    let catalog = items
        .iter()
        .map(|(item, _)| item)
        .find(|item| item.name == m.name);
    data["catalog_match"] = json!(catalog.is_some());
    data["website"] = json!(m.website);
    if let Some(item) = catalog {
        let mut changes = vec![];
        let mut warnings = vec![];
        for (name, service) in &item.services {
            let installed = m.services.get(name);
            let before = installed.map(|s| &s.image);
            if let Some(old) = installed
                && old.data != service.data
            {
                warnings.push(format!("{name} changes persistent paths from {:?} to {:?}. Plan a separate data migration.",old.data,service.data));
            }
            if before != Some(&service.image) {
                let same = record
                    .image(name)
                    .zip(Image::parse(&service.image))
                    .is_some_and(|(a, b)| a.repository == b.repository && a.registry == b.registry);
                if !same {
                    warnings.push(format!(
                        "{name} is new or changes image source. Review trust and compatibility."
                    ));
                } else if let Some((a, b)) = record.image(name).zip(Image::parse(&service.image)) {
                    let major = |tag: &str| {
                        tag.trim_start_matches('v')
                            .split(['.', '-'])
                            .next()?
                            .parse::<u64>()
                            .ok()
                    };
                    if let (Some(old), Some(new)) = (major(&a.tag), major(&b.tag))
                        && old != new
                    {
                        warnings.push(format!("{name} changes major version from {old} to {new}. Check required intermediate releases, backups and rollback support."));
                    }
                }
                changes.push(json!({"service":name,"installed":before,"candidate":service.image,"same_source":same}));
            }
        }
        if m.network != item.network {
            warnings
                .push("The catalog changes network access. Preserve local restrictions.".into());
        }
        data["migration_warnings"] = json!(warnings);
        data["image_differences"] = json!(changes);
        data["absent_from_catalog"] = json!(
            m.services
                .keys()
                .filter(|name| !item.services.contains_key(*name))
                .collect::<Vec<_>>()
        );
        data["configuration_differs"] = json!(m != item);
    } else {
        data["next"] = "Check the project's releases against the installed images. Read guide projects. Preview edits to the installed file and use apply for a reviewed update. Scheduled updates require a catalog patch.".into();
    }
}

impl Engine {
    pub(crate) fn report(&self, you: &Actor, request: &Request) -> Answer {
        let data = match request {
            Request::EmergencyStatus => self.emergency_status()?,
            Request::Objectives { app } => self.objectives(app.as_deref())?,
            Request::RecoveryKit => self.recovery_kit()?,
            Request::Gateway { app } => self.gateway_report(app.as_deref())?,
            Request::Traffic { app } => self.traffic_report(app.as_deref())?,
            Request::Protection { app } => self.protection(app.as_deref())?,
            Request::Readiness => {
                let facts = self.host.facts().map_err(internal)?;
                let apps = self.store.apps().map_err(internal)?;
                let memory: u64 = apps
                    .values()
                    .filter(|a| a.wanted)
                    .map(|a| u64::from(a.manifest.memory.mib))
                    .sum();
                let disk: u64 = apps.values().map(|a| u64::from(a.manifest.disk.mib)).sum();
                #[cfg(target_os = "linux")]
                let kvm = if self.simulated {
                    None
                } else {
                    match trine_host::kvm_permissions() {
                        Ok(open) => Some(open),
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(false),
                        Err(_) => None,
                    }
                };
                #[cfg(not(target_os = "linux"))]
                let kvm: Option<bool> = None;
                let isolation = if self.simulated {
                    None
                } else {
                    Some(trine_host::isolation().map_err(internal)?)
                };
                let shared_kernel =
                    isolation.map(|i| matches!(i, trine_host::IsolationKind::Container(_)));
                let local_backup = self.config.backup.as_ref().filter(|b| {
                    !self.simulated && (b.to.starts_with('/') || b.to.starts_with("local:"))
                });
                let same_disk = local_backup.map(|b| {
                    trine_host::backup::on_another_disk(
                        &b.to,
                        &[&self.paths.state, std::path::Path::new("/")],
                    )
                    .is_err()
                });
                json!({
                    "host": facts.name,
                    "simulated": self.simulated,
                    "os": std::env::consts::OS,
                    "architecture": std::env::consts::ARCH,
                    "kvm_device_accessible": kvm,
                    "runtime": if self.simulated { "simulated" } else if cfg!(target_os = "macos") { "hypervisor.framework" } else { isolation.map_or("unknown", |i| i.name()) },
                    "systemd": !self.simulated && trine_core::paths::systemd(),
                    "shared_host_kernel": shared_kernel,
                    "disk_limit_enforced": shared_kernel.map(|shared| !shared),
                    "copy_format": shared_kernel.map(|shared| if shared { "volume_tar" } else { "ext4" }),
                    "memory": facts.memory,
                    "disk": facts.disk,
                    "free_memory_mib": free(facts.memory),
                    "free_disk_mib": free(facts.disk),
                    "requested_memory_mib": memory,
                    "virtual_disk_limits_mib": disk,
                    "backup_configured": self.config.backup.is_some(),
                    "backup_on_server_disk": same_disk,
                    "next": if same_disk == Some(true) {
                        "The local backup destination is on the system or app disk. Check the mount before backing up."
                    } else if shared_kernel == Some(true) {
                        "Containers share the host kernel and kept folders have no VM disk ceiling. Check free space and use a container host for recovery."
                    } else {
                        "Check virtualization with trine doctor and allow space for test copies and images."
                    }
                })
            }
            Request::Permissions => {
                let mut grants = Vec::new();
                for (p, _) in self.store.places().map_err(internal)? {
                    let (mut mode, app, until) = match self.grant(&p.name)? {
                        Some(Action::Delegate {
                            mode, app, expires, ..
                        }) => (mode, app, expires),
                        _ => ("normal".into(), None, None),
                    };
                    if until.is_some_and(|end| end <= now()) {
                        mode = "read_only".into();
                    }
                    grants.push(json!({
                        "place": p.name,
                        "kind": p.kind,
                        "mode": mode,
                        "app": app,
                        "expires": until
                    }));
                }
                json!({
                    "you": you,
                    "traffic_observer":matches!(you,Actor::Agent{name} if name==crate::wake::OBSERVER),
                    "place": place(you),
                    "grants": grants,
                    "agent_guard": self.agent_mode()?,
                    "now": now(),
                    "read_scope": "All apps, changes and redacted logs. Normal rights remain subject to approval and cloud restrictions."
                })
            }
            Request::Monitoring { app, before } => {
                if let Some(app) = app {
                    self.present(app)?;
                }
                let mut history = self.store.samples(*before).map_err(internal)?;
                let mut live = self.metrics().map_err(internal)?;
                if before.is_none() {
                    live["disk_trend"] = json!(disk_trend(&live, &history, None));
                    let names: Vec<_> = live["apps"]
                        .as_object()
                        .into_iter()
                        .flat_map(|v| v.keys().cloned())
                        .collect();
                    for name in names {
                        let trend = disk_trend(&live, &history, Some(&name));
                        live["apps"][&name]["disk_trend"] = json!(trend);
                    }
                }
                if let Some(app) = app {
                    for row in history.iter_mut().chain([&mut live]) {
                        if let Some(map) = row["apps"].as_object_mut() {
                            map.retain(|name, _| name == app);
                        }
                    }
                }
                json!({
                    "live": live,
                    "history": history,
                    "interval_seconds": self.interval()
                })
            }
            Request::Maintenance => {
                json!({
                    "now": now(),
                    "plans": self.recurring_report().map_err(internal)?,
                    "windows": self.maintenance().map_err(internal)?
                })
            }
            Request::Notifications => {
                let Reply::Status(status) = self.status(you.clone()).map_err(internal)? else {
                    unreachable!()
                };
                let waiting = status.waiting.iter().map(|c| c.id).collect::<Vec<_>>();
                let failed = self
                    .store
                    .changes(None, None, 100)
                    .map_err(internal)?
                    .into_iter()
                    .filter(|c| matches!(c.state, State::Failed | State::RolledBack))
                    .map(|c| json!({"change":c.id,"app":c.app,"state":c.state,"at":c.finished}))
                    .collect::<Vec<_>>();
                let alerts = self.alert_report().map_err(internal)?;
                json!({
                    "as_of": now(),
                    "delivery": if alerts["enabled"]==true {"local_webhook"} else {"poll"},
                    "alerts":alerts,
                    "problems": status.problems,
                    "waiting": waiting,
                    "failed_in_last_100_changes": failed,
                    "maintenance": self.maintenance().map_err(internal)?
                })
            }
            Request::Recovery { app: None } | Request::UpdatePlan { app: None } => {
                let update = matches!(request, Request::UpdatePlan { .. });
                let catalog = update.then(|| catalog::read(&self.paths.apps));
                let mut rows = vec![];
                for (name, record) in self.store.apps().map_err(internal)? {
                    if update && record.removed {
                        continue;
                    }
                    let copies = self.in_backup(&record)?;
                    let mut row = json!({"app":name,"revision":record.last,"version":record.version(),"removed":record.removed,"wanted":record.wanted,
                        "backup_count":copies.len(),"latest_backup":copies.first().map(|c|c.at),"target_hours":self.store.recovery_target(&record).map_err(internal)?.map(|(hours,_)|hours)});
                    if let Some(items) = &catalog {
                        compare(&mut row, &record, items);
                    }
                    rows.push(row);
                }
                json!({
                    "apps": rows,
                    "now": now(),
                    "backup": self.backup_state().map_err(internal)?,
                    "next": "Check individual apps for details. Catalog differences can include downgrades. Verify release notes and backup coverage before changing anything."
                })
            }
            Request::Recovery { app: Some(app) } => self.coverage(&self.present(app)?)?,
            Request::VerifyApp { app } => self.verify(&self.present(app)?)?,
            Request::Dependencies { app }
            | Request::SecurityReview { app }
            | Request::UpdatePlan { app: Some(app) } => {
                let record = self.present(app)?;
                let m = &record.manifest;
                let mut services = serde_json::Map::new();
                for (name, s) in &m.services {
                    services.insert(name.clone(),json!({"image":s.image,"running_digest":record.images.get(name).map(|i|&i.digest),
                        "data":s.data,"after":s.after,"ready_port":s.ready}));
                }
                let apps = self.store.apps().map_err(internal)?;
                let consumers = apps
                    .iter()
                    .filter(|(_, a)| {
                        !a.removed
                            && a.links
                                .values()
                                .any(|link| link.app == *app && link.born == record.born)
                    })
                    .map(|(name, _)| name)
                    .collect::<Vec<_>>();
                let providers = self
                    .launch(&record)
                    .map_err(internal)?
                    .uses
                    .into_iter()
                    .map(|(service, p)| (service, p.app))
                    .collect::<std::collections::BTreeMap<_, _>>();
                let mut data = json!({"app":app,"revision":record.last,"services":services,"start_order":m.order().map_err(internal)?,
                    "network":m.network,"providers":providers,"dependents":consumers,"web_port":m.web.as_ref().map(|w|w.port)});
                if matches!(request, Request::SecurityReview { .. }) {
                    data["protection"] = self.app_protection(&record)?;
                    data["advisories"] =
                        "Not checked here. Use inspect_image with scan advisories and the running digest, then check vendor guidance."
                            .into();
                    data["provenance"] =
                        "Local records only. Use inspect_image with scan signature and an independently verified workflow identity.".into();
                    data["places"] = json!(
                        self.store
                            .places()
                            .map_err(internal)?
                            .into_iter()
                            .map(|(p, _)| p)
                            .collect::<Vec<_>>()
                    );
                    data["architecture"] = std::env::consts::ARCH.into();
                }
                if matches!(request, Request::UpdatePlan { .. }) {
                    let items = catalog::read(&self.paths.apps);
                    compare(&mut data, &record, &items);
                    data["recovery"] = self.coverage(&record)?;
                    data["available_disk_mib"] =
                        free(self.host.facts().map_err(internal)?.disk).into();
                    data["plan"] = json!([
                        "Check upstream releases, compatibility and migrations. A missing catalog comparison says nothing about available updates.",
                        "Verify a backup. Preserve local settings and preview one minimal edit against this revision.",
                        "Expect a brief outage for changed services. Verify the owner task after restart. Stop after rollback."
                    ]);
                }
                data
            }
            _ => unreachable!(),
        };
        Ok(Reply::Report { data })
    }

    fn verify(&self, record: &App) -> Result<Value, Failure> {
        let m = &record.manifest;
        let running = self.host.state(&m.name).map_err(internal)?;
        let probe = self.look(m, &running);
        let confirmed = self
            .store
            .checks(&m.name, record.last)
            .map_err(internal)?
            .into_iter()
            .filter_map(|c| {
                let Action::ConfirmCheck { check, .. } = c.action else {
                    return None;
                };
                Some(json!({"check":check,"change":c.id,"at":c.finished}))
            })
            .collect::<Vec<_>>();
        Ok(json!({
            "app": m.name,
            "revision": record.last,
            "simulated": self.simulated,
            "running": running.up,
            "web_check": m.web.as_ref().map(|w|&w.health),
            "service_and_health_check_passed": probe.is_ok(),
            "problem": probe.err().map(|s|self.cut(&s)),
            "owner_confirmed": confirmed,
            "scope": "The server checks services and the configured HTTP path. Only the listed tasks were confirmed privately."
        }))
    }

    fn coverage(&self, record: &App) -> Result<Value, Failure> {
        let app = &record.manifest.name;
        let copies = self.in_backup(record)?;
        let state = self.backup_state().map_err(internal)?;
        let mut points = vec![];
        for saved in copies.iter().take(12) {
            let drill = self
                .store
                .last_drill(app, &saved.id)
                .map_err(internal)?
                .map(|c| {
                    json!({
                        "change": c.id,
                        "at": c.finished,
                        "state": c.state,
                        "result": c.steps.last().map(|s|&s.text)
                    })
                });
            points.push(json!({
                "copy": saved.id,
                "at": saved.at,
                "age_seconds": now().saturating_sub(saved.at),
                "version": saved.app.version(),
                "verified_at": self.store.get(&format!("readback:{}",saved.from.as_deref().unwrap_or_default())).map_err(internal)?.and_then(|at|at.parse::<i64>().ok()),
                "drill": drill
            }));
        }
        Ok(json!({
            "app": app,
            "revision": record.last,
            "configured": state.is_some(),
            "backup_count": copies.len(),
            "locked":self.locked_backups().map_err(internal)?,
            "newest_first": points,
            "target_hours": self.store.recovery_target(record).map_err(internal)?.map(|(hours,_)|hours),
            "password_saved": state.as_ref().is_some_and(|s|s.password_saved),
            "skipped": state.as_ref().and_then(|s|s.skipped.get(app)),
            "last_error": state.as_ref().and_then(|s|s.failed.as_ref()),
            "scope": "Repository copies only. Check physical separation. A drill verifies bytes, not application behavior."
        }))
    }

    fn metrics(&self) -> Result<Value, String> {
        let facts = self.host.facts()?;
        let mut apps = serde_json::Map::new();
        for (name, app) in self.store.apps()? {
            let a = self.summary(&app);
            apps.insert(
                name,
                json!({
                    "health": a.health,
                    "memory": a.memory,
                    "disk": a.disk,
                    "revision": a.revision
                }),
            );
        }
        Ok(json!({"at":now(),"memory":facts.memory,"disk":facts.disk,"apps":apps}))
    }
    fn interval(&self) -> i64 {
        if self.simulated { 3 } else { 300 }
    }
    pub(crate) fn sample_metrics(&self) -> Result<(), String> {
        let at = now();
        if self
            .store
            .last_sample()?
            .is_none_or(|last| at < last || at - last >= self.interval())
        {
            self.store.sample(at, &self.metrics()?)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn growth_needs_enough_history_and_the_same_app() {
        let row = |at, used, revision| json!({"at":at,"apps":{"photos":{"revision":revision,"disk":{"used_mib":used,"total_mib":1000}}}});
        let live = row(7200, 600, 3);
        let trend = |r| disk_trend(&live, &[r], Some("photos"));
        assert!(trend(row(5000, 200, 3)).is_none());
        assert!(trend(row(0, 200, 2)).is_none());
        assert_eq!(
            trend(row(0, 200, 3)).unwrap()["seconds_to_full_at_net_growth"],
            7200
        );
        assert!(trend(row(0, 800, 3)).unwrap()["seconds_to_full_at_net_growth"].is_null());
    }
}
