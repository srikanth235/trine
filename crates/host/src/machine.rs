//! Turns an app's file and images into the machine that the runner builds.
use crate::{
    images::Images,
    outbound::{List, Place},
};
use std::{collections::BTreeMap, path::Path};
use trine_core::{
    host::{Launch, Result},
    manifest::fill,
    vm::{File, Guest, Machine, Mount, Reach, Service, Shared},
};

/// The list is what the proxy enforces. The guest only gets the names in it. `folders` says where
/// each shared folder is.
pub fn plan(
    launch: &Launch,
    folders: &BTreeMap<String, Shared>,
    images: &Images,
    disk: &Path,
    programs: &Path,
) -> Result<(Machine, List)> {
    let app = &launch.manifest;
    let value = |word: &str| launch.value(word);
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
        let mount = |(path, name): (&String, &String)| {
            let folder = folders.keys().position(|other| other == name)?;
            let write = folders[name].write;
            Some((path.clone(), Mount { folder, write }))
        };
        services.push(Service {
            name: name.into(),
            image: index,
            argv: image.entrypoint.iter().chain(command).cloned().collect(),
            env,
            cwd: image.cwd.clone(),
            user: image.user.clone(),
            data: service.data.clone(),
            folders: service.folders.iter().filter_map(mount).collect(),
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
        answers: app.home.answers()?,
        ..Default::default()
    };
    list.reach.extend(app.home.devices()?);
    for (service, provided) in &launch.uses {
        list.reach.push(Reach::app(
            service.clone(),
            provided.port,
            provided.alias.clone(),
        ));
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
        kernel: path(&programs.join("vmlinux")),
        initramfs: path(&programs.join("initramfs")),
        images: digests
            .iter()
            .map(|d| Ok(path(&images.file(d)?)))
            .collect::<Result<_>>()?,
        disk: path(disk),
        dial: None,
        folders: folders.values().cloned().collect(),
        guest: Guest {
            hostname: app.name.clone(),
            web: app.web.as_ref().map(|w| w.port),
            publish,
            services,
            reach: list.reach.clone(),
            answers: list.answers.clone(),
            files,
        },
    };
    Ok((machine, list))
}
