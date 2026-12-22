//! Turns an app's file and images into the machine that the runner builds.
use crate::{
    images::Images,
    outbound::{List, Place},
};
use std::path::Path;
use trine_core::{
    host::{Launch, Result},
    manifest::fill,
    vm::{File, Guest, Machine, Reach, Service},
};

const KERNEL: &str = "/usr/lib/trine/vmlinux";
const INITRAMFS: &str = "/usr/lib/trine/initramfs";

/// The list is what the proxy enforces. The guest only gets the names in it.
pub fn plan(launch: &Launch, images: &Images, disk: &Path) -> Result<(Machine, List)> {
    let app = &launch.manifest;
    let value = |word: &str| match word.strip_prefix("secret.") {
        Some(name) => launch.secrets.get(name).cloned(),
        None => (word == "url").then(|| launch.url.clone()),
    };
    let mut digests: Vec<&str> = vec![];
    let mut services = vec![];
    let mut files = vec![];
    for name in app.order()? {
        let service = &app.services[name];
        let image = launch
            .images
            .get(name)
            .ok_or(format!("The image of {name} is missing."))?;
        let stored = images.stored(&image.digest)?.ok_or_else(|| {
            format!(
                "The image {} isn't on this box any more. Fetch it again.",
                service.image
            )
        })?;
        let index = digests.iter().position(|d| *d == image.digest);
        let index = index.unwrap_or_else(|| {
            digests.push(&image.digest);
            digests.len() - 1
        });
        let command = if service.command.is_empty() {
            &image.command
        } else {
            &service.command
        };
        let mut env = image.env.clone();
        env.extend(service.env.iter().map(|(k, v)| (k.clone(), fill(v, value))));
        services.push(Service {
            name: name.into(),
            image: index,
            argv: image.entrypoint.iter().chain(command).cloned().collect(),
            env,
            cwd: image.cwd.clone(),
            user: image.user.clone(),
            data: service.data.clone(),
            ready: service.ready,
            stop_signal: stored.stop_signal,
        });
        files.extend(service.files.iter().map(|(path, text)| File {
            service: name.into(),
            path: path.clone(),
            text: fill(text, value),
        }));
    }

    let mut list = List {
        reach: app.network.hosts()?,
        ..Default::default()
    };
    for (service, provided) in &launch.uses {
        list.reach.push(Reach::App {
            service: service.clone(),
            port: provided.port,
        });
        let place = Place {
            app: provided.app.clone(),
            port: provided.port,
        };
        list.uses.insert(service.clone(), place);
    }
    let mut publish: Vec<u16> = app.network.provides.values().copied().collect();
    publish.sort();
    publish.dedup();
    let path = |path: &Path| path.display().to_string();
    let machine = Machine {
        app: app.name.clone(),
        cpus: app.cpus,
        memory_mib: app.memory.mib,
        kernel: KERNEL.into(),
        initramfs: INITRAMFS.into(),
        images: digests
            .iter()
            .map(|d| Ok(path(&images.file(d)?)))
            .collect::<Result<_>>()?,
        disk: path(disk),
        dial: None,
        guest: Guest {
            hostname: app.name.clone(),
            web: app.web.as_ref().map(|w| w.port),
            publish,
            services,
            reach: list.reach.clone(),
            files,
        },
    };
    Ok((machine, list))
}
