//! Owner-facing observations. Only copy public fields. App records also hold credentials.
use crate::{
    catalog,
    engine::{Answer, Engine, internal, lock, place},
    now,
    record::App,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use trine_core::{
    api::{Action, Actor, Failure, Reply, Request, State, Usage},
    config::DRIVE,
    manifest::Image,
};
use trine_host::{Runtime, storage};

/// Coalesce overlapping checks of the same runtime. A completed reading is
/// never used to answer a new request, even while a previous caller holds it.
#[derive(Default)]
pub(crate) struct StorageChecks(Mutex<Weak<Probe>>);

struct Probe {
    runtime: Option<Runtime>,
    result: OnceLock<storage::Readiness>,
}

impl StorageChecks {
    fn begin(&self, runtime: Option<Runtime>) -> Arc<Probe> {
        let mut current = lock(&self.0);
        if let Some(probe) = current.upgrade()
            && probe.runtime == runtime
            && probe.result.get().is_none()
        {
            return probe;
        }
        let probe = Arc::new(Probe {
            runtime,
            result: OnceLock::new(),
        });
        *current = Arc::downgrade(&probe);
        probe
    }
}

fn free(u: Usage) -> u64 {
    u.total_mib.saturating_sub(u.used_mib)
}

pub(crate) const RESTORE_FORMATS: [&str; 2] = ["ext4", "volume_tar"];

/// The runtime determines the format written to the repository. A fetched
/// snapshot may have been written elsewhere, so never label it by this host.
fn storage_policy(shared_kernel: Option<bool>, quota_error: Option<&str>) -> Value {
    let containers = shared_kernel == Some(true);
    let ready = containers.then_some(quota_error.is_none());
    json!({
        "disk_limit_enforced": shared_kernel.filter(|_| quota_error.is_none()).map(|_| true),
        "disk_limit_scope": shared_kernel.map(|shared| if shared { "kept_folders" } else { "app_disk" }),
        "quota_ready": ready,
        "quota_error": quota_error,
        "quota_policy": match shared_kernel {
            Some(true) => "Containers share the host kernel. Kept folders share one sparse ext4 filesystem per app. The app cannot start without its mount. Allow extra host space for images, logs, copies and conversion.",
            Some(false) => "Each VM has its own ext4 app disk. Allow extra host space for images, logs, copies and conversion.",
            None => "Simulation only. Usage samples are synthetic. Host limits, mounts and format conversion are untested.",
        },
        "quota_change": "Read app. Increase only disk in the complete installed file. Use preview with file alone, then apply with file, why and expected_revision. No shrinking. Check the change, health and monitoring. Filesystem capacity may be smaller than requested.",
        "copy_format": shared_kernel.map(|shared| if shared { "volume_tar" } else { "ext4" }),
        "restore_formats": shared_kernel.map(|_| RESTORE_FORMATS),
        "portable_recovery": if containers {
            "Fetching a repository copy converts it when necessary. Verify loop support and staging space. Review the shared kernel with the owner before moving a VM workload. Read guide recovery."
        } else if shared_kernel.is_some() {
            "Fetching a repository copy converts it when necessary. Verify ext4 tooling, architecture and staging space. Read guide recovery."
        } else {
            "Check readiness on the real destination before planning a move."
        }
    })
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
    /// Keep the configured ceiling separate from the latest observed free
    /// space. Stopped apps retain their quota but have no live measurement.
    pub(crate) fn with_storage(&self, record: &App, row: Value) -> Value {
        self.add_usage(
            &record.manifest.name,
            record.wanted,
            record.manifest.disk.mib,
            row,
        )
    }

    fn add_usage(&self, name: &str, wanted: bool, limit: u32, mut row: Value) -> Value {
        // A disk report doesn't need an app URL, a service list or the change lock.
        let disk = lock(&self.seen)
            .get(name)
            .and_then(|seen| seen.disk(wanted));
        row["requested_disk_mib"] = json!(limit);
        row["disk"] = json!(disk);
        row["free_disk_mib"] = json!(disk.map(free));
        row
    }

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
                let apps = self.store.inventory().map_err(internal)?;
                let memory: u64 = apps
                    .values()
                    .filter(|a| a.wanted)
                    .map(|a| u64::from(a.memory_mib))
                    .sum();
                let disk: u64 = apps.values().map(|a| u64::from(a.disk_mib)).sum();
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
                #[cfg(target_os = "linux")]
                let quota_error = if shared_kernel == Some(true) {
                    trine_host::quota_ready().err().map(|why| self.cut(&why))
                } else {
                    None
                };
                #[cfg(not(target_os = "linux"))]
                let quota_error: Option<String> = None;
                let state = &self.paths.state;
                let runtime = match isolation {
                    Some(trine_host::IsolationKind::Container(rt)) => Some(rt),
                    _ => None,
                };
                let space = (!self.simulated).then(|| {
                    self.storage_checks
                        .begin(runtime)
                        .result
                        .get_or_init(|| storage::readiness(&self.paths, runtime))
                        .clone()
                });
                let measured = space.as_ref().and_then(|s| s.budget);
                let runtime_available = space.as_ref().and_then(|s| s.runtime_available_mib);
                let sizes = (!self.simulated)
                    .then(|| storage::image_sizes(state).ok())
                    .flatten();
                let containers = shared_kernel == Some(true);
                let files = containers || cfg!(target_os = "macos") && !self.simulated;
                let inventory = apps.iter().map(|(name, app)| {
                    let image_mib = sizes.as_ref().and_then(|all| app.digests.iter()
                        .try_fold(0u64,|size,key| size.checked_add(*all.get(key)?)));
                    let row = self.add_usage(name,app.wanted,app.disk_mib, json!({
                        "revision": app.revision, "removed": app.removed, "wanted": app.wanted,
                        "images_mib": image_mib,
                        "log_mib": files.then(|| storage::log_mib(state,name).ok()).flatten(),
                        "local_copies_mib": (!self.simulated).then(|| storage::copies_mib(state,name).ok()).flatten()
                    }));
                    (name.clone(),row)
                }).collect::<serde_json::Map<_, _>>();
                let images = space.map(|s| s.image_quota);
                let storage = if self.simulated {
                    Value::Null
                } else {
                    json!({
                        "host_reserve_mib":storage::HOST_RESERVE_MIB,
                        "sparse_growth_mib":measured.map(|b| b.sparse_growth_mib),
                        "log_allowance_mib":measured.map(|b| b.log_allowance_mib),
                        "available_mib":measured.map(|b| b.available_mib),
                        "image_limit_mib":storage::IMAGE_LIMIT_MIB,
                        "image_cache_limit_mib":images.as_ref().and_then(|q|q["limit_mib"].as_u64()).unwrap_or(storage::IMAGE_CACHE_MIB),
                        "image_quota":images,
                        "quota_change":"Use storage_quota with store images or vault, expected_mib from limit_mib and desired limit_mib. Preview first and wait for private owner approval.",
                        "image_cache_mib":sizes.as_ref().map(|m| m.values().sum::<u64>()),
                        "image_accounting":"Expanded layers including hidden files. Shared digests count once per app and once in the cache.",
                        "runtime_available_mib":runtime_available,
                        "writable_root":!containers,
                        "scratch_mib_per_service":containers.then_some(trine_host::SCRATCH_MIB),
                        "shm_mib_per_service":containers.then_some(trine_host::SHM_MIB),
                        "runtime_log_mib_per_service":containers.then_some(trine_host::RUNTIME_LOG_MIB),
                        "log_mib_per_app":files.then_some((trine_core::host::APP_LOG_FILES * trine_core::host::APP_LOG_FILE_BYTES) >> 20),
                        "log_backend":if files {"rotating_files"} else {"trine_journal"},
                        "shared_journal_target_mib":(!files).then_some(64),
                        "log_rate_bytes_per_second":files.then_some(trine_core::host::APP_LOG_BYTES_PER_SECOND),
                        "backup":self.config().backup.as_ref().map(|b| self.backup_space(b,true)),
                    })
                };
                let config = self.config();
                let local_backup = config.backup.as_ref().filter(|b| {
                    !self.simulated && ["/", "local:", DRIVE].iter().any(|s| b.to.starts_with(s))
                });
                let same_disk = local_backup.map(|b| {
                    trine_host::backup::on_another_disk(
                        &b.to,
                        &[&self.paths.state, std::path::Path::new("/")],
                    )
                    .is_err()
                });
                let mut data = json!({
                    "host": facts.name,
                    "simulated": self.simulated,
                    "os": std::env::consts::OS,
                    "architecture": std::env::consts::ARCH,
                    "kvm_device_accessible": kvm,
                    "runtime": if self.simulated { "simulated" } else if cfg!(target_os = "macos") { "hypervisor.framework" } else { isolation.map_or("unknown", |i| i.name()) },
                    "systemd": !self.simulated && trine_core::paths::systemd(),
                    "shared_host_kernel": shared_kernel,

                    "memory": facts.memory,
                    "disk": facts.disk,
                    "free_memory_mib": free(facts.memory),
                    "free_disk_mib": free(facts.disk),
                    "requested_memory_mib": memory,
                    "requested_disk_mib": disk,
                    "virtual_disk_limits_mib": disk,
                    "backup_configured": self.config().backup.is_some(),
                    "backup_on_server_disk": same_disk,
                    "next": if self.simulated {
                        "Repeat readiness on the real server before deployment or migration."
                    } else if quota_error.is_some() {
                        "Resolve quota_error before starting apps. Check Linux loop devices, mount privileges, util-linux and e2fsprogs with trine doctor."
                    } else if measured.is_none_or(|space|space.available_mib < 256) {
                        "Storage pressure. Check storage.available_mib, app images, logs and copies. Avoid new installs and growth until space is available."
                    } else if storage["image_quota"]["ready"] == false {
                        "Check the image filesystem and its hard quota. Leave existing apps running. Use storage_quota for reviewed image growth."
                    } else if containers && runtime_available.is_none_or(|m| m < 256) {
                        "Check available space and service health on the container runtime filesystem before pulling images."
                    } else if same_disk == Some(true) {
                        "The local backup destination is on the system or app disk. Check the mount before backing up."
                    } else if storage["backup"]["ready"] == false {
                        "Check storage.backup.reason and reconnect or expand the backup disk before retrying. Keep the last good backup."
                    } else {
                        "Use storage.available_mib after reserves for growth and staging. Check the app's usable capacity in monitoring."
                    }
                });
                data["apps"] = Value::Object(inventory);
                data["storage"] = storage;
                if let Value::Object(fields) = storage_policy(shared_kernel, quota_error.as_deref())
                {
                    data.as_object_mut().unwrap().extend(fields);
                }
                data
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
                    "simulated": self.simulated,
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
                    rows.push(self.with_storage(&record, row));
                }
                json!({
                    "apps": rows,
                    "simulated":self.simulated,
                    "now": now(),
                    "backup": self.backup_state().map_err(internal)?,
                    "next": if update {
                        "Catalog differences can include downgrades. Verify releases and backup coverage before changing anything."
                    } else {
                        "Use recovery with app for repository copy IDs and readback evidence. For a replacement, inspect readiness and recovery_kit."
                    }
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
                data["simulated"] = json!(self.simulated);
                self.with_storage(&record, data)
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
        Ok(self.with_storage(record, json!({
            "app": m.name,
            "revision": record.last,
            "simulated": self.simulated,
            "running": running.up,
            "web_check": m.web.as_ref().map(|w|&w.health),
            "service_and_health_check_passed": probe.is_ok(),
            "problem": probe.err().map(|s|self.cut(&s)),
            "owner_confirmed": confirmed,
            "scope": "The server checks services and the configured HTTP path. Only the listed tasks were confirmed privately."
        })))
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
                "requested_disk_mib": saved.app.manifest.disk.mib,
                "verified_at": self.store.get(&format!("readback:{}",saved.from.as_deref().unwrap_or_default())).map_err(internal)?.and_then(|at|at.parse::<i64>().ok()),
                "drill": drill
            }));
        }
        Ok(self.with_storage(record, json!({
            "app": app,
            "simulated": self.simulated,
            "revision": record.last,
            "configured": state.is_some(),
            "backup_count": copies.len(),
            "locked":self.locked_backups().map_err(internal)?,
            "newest_first": points,
            "target_hours": self.store.recovery_target(record).map_err(internal)?.map(|(hours,_)|hours),
            "password_saved": state.as_ref().is_some_and(|s|s.password_saved),
            "skipped": state.as_ref().and_then(|s|s.skipped.get(app)),
            "last_error": state.as_ref().and_then(|s|s.failed.as_ref()),
            "scope": "Repository copies only. Check physical separation. A drill exercises storage on this host without booting the app. Check readiness on the destination before moving."
        })))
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
                    "free_disk_mib": a.disk.map(free),
                    "requested_disk_mib": a.requested_disk_mib,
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
    fn only_overlapping_probes_of_the_same_runtime_share_work() {
        let checks = StorageChecks::default();
        let first = checks.begin(Some(Runtime::Docker));
        let joined = checks.begin(Some(Runtime::Docker));
        assert!(Arc::ptr_eq(&first, &joined));
        first.result.get_or_init(|| storage::Readiness {
            budget: None,
            image_quota: Value::Null,
            runtime_available_mib: None,
        });
        let next = checks.begin(Some(Runtime::Docker));
        assert!(!Arc::ptr_eq(&first, &next));
        assert!(!Arc::ptr_eq(&next, &checks.begin(Some(Runtime::Podman))));
    }

    #[test]
    fn format_support_does_not_imply_a_successful_mount_or_restore() {
        let vm = storage_policy(Some(false), None);
        let container = storage_policy(Some(true), None);
        assert_eq!(vm["copy_format"], "ext4");
        assert_eq!(vm["disk_limit_scope"], "app_disk");
        assert!(vm["quota_ready"].is_null());
        assert_eq!(container["copy_format"], "volume_tar");
        assert_eq!(container["disk_limit_scope"], "kept_folders");
        assert_eq!(container["quota_ready"], true);
        for hardware in [vm, container] {
            assert_eq!(hardware["disk_limit_enforced"], true);
            assert_eq!(hardware["restore_formats"], json!(["ext4", "volume_tar"]));
        }
        let blocked = storage_policy(Some(true), Some("No loop device."));
        assert_eq!(blocked["quota_ready"], false);
        assert_eq!(blocked["quota_error"], "No loop device.");
        assert!(blocked["disk_limit_enforced"].is_null());
        let simulated = storage_policy(None, None);
        for field in [
            "disk_limit_enforced",
            "disk_limit_scope",
            "quota_ready",
            "copy_format",
            "restore_formats",
        ] {
            assert_eq!(simulated.get(field), Some(&Value::Null));
        }
    }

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
