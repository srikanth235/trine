//! Whether the images of an app fit, said before the owner is asked and anything is downloaded.
use crate::{
    auth,
    engine::{Engine, fail},
    policy,
    record::App,
};
use std::collections::BTreeMap;
use trine_core::{
    api::{Action, Code, Envelope, Failure, Request},
    host::Fetched,
    manifest::{Image, Manifest},
};

/// As `images_of` gets them.
fn wanted(manifest: &Manifest, pinned: &BTreeMap<String, Fetched>) -> Vec<Image> {
    let exact = |(service, image): (&String, Image)| match pinned.get(service) {
        Some(fetched) => Image {
            digest: Some(fetched.digest.clone()),
            ..image
        },
        None => image,
    };
    policy::images(manifest).map(exact).collect()
}

impl Engine {
    /// Before anyone holds a lock that others wait for: asks registries how large the images are that a
    /// plan would bring. Only for someone who may ask for that plan, as it goes out to the internet.
    pub(crate) fn weigh_images(&self, envelope: &Envelope, from: u32) {
        let (Request::Preview { action }
        | Request::Propose { action, .. }
        | Request::Submit { action, .. }) = &envelope.request
        else {
            return;
        };
        let actions = match action {
            Action::Apply { .. } => std::slice::from_ref(action),
            Action::Plan { actions } => actions,
            _ => return,
        };
        let (token, agent) = (&envelope.token, envelope.agent.as_deref());
        let by = auth::who(&self.store, token, agent, from).ok().flatten();
        if !by.is_some_and(|by| self.authorize(&by, Some(action)).is_ok()) {
            return;
        }
        // The plan says what is wrong with a file.
        let more = self.with_pocket_id(actions).ok().flatten();
        let coming = more.as_deref().unwrap_or(actions).iter();
        let images: Vec<_> = coming
            .filter_map(|action| match action {
                Action::Apply { file } => Manifest::parse(file).ok(),
                _ => None,
            })
            .take(8)
            .flat_map(|manifest| {
                let current = self.store.app(&manifest.name).ok().flatten();
                wanted(&manifest, &policy::pinned(current.as_ref(), &manifest))
            })
            .collect();
        self.host.look_up(&images);
    }
    /// Refuses what surely doesn't fit. Says so when it is only likely.
    pub(crate) fn check_images(&self, apps: &[&App]) -> Result<Option<String>, Failure> {
        let images = apps
            .iter()
            .flat_map(|app| wanted(&app.manifest, &app.images));
        let manifests: Vec<_> = apps.iter().map(|app| &app.manifest).collect();
        let images: Vec<_> = images.collect();
        let Some(short) = self.host.image_shortage(&images, &manifests) else {
            return Ok(None);
        };
        let names: Vec<_> = manifests.iter().map(|m| format!("`{}`", m.name)).collect();
        let (names, left) = (names.join(" and "), short.left);
        let way = match short.grow {
            Some((limit, next)) => {
                format!("Raise the limit first: `trine storage-quota images {limit} {next}`.")
            }
            None => {
                "This server's disk has no room for more. Free some space on it, or remove an app."
                    .into()
            }
        };
        if short.least > left {
            return fail(
                Code::Invalid,
                format!(
                    "Not enough space for app images. Setting up {names} takes at least {} MiB, and {left} MiB are left. {way}",
                    short.least
                ),
            );
        }
        Ok(Some(format!(
            "The images may not fit. Setting up {names} probably takes about {} MiB, and {left} MiB are left. If it fails, everything goes back to how it was. {way}",
            short.likely
        )))
    }
}
