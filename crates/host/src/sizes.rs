//! Whether an app's images fit, before the owner is asked and anything is downloaded. A registry says how
//! large the layers of an image are when packed. How large they get shows only after the download, so this
//! tells what an image takes at the least from what it probably takes.
use crate::{
    registry::{Source, is_known},
    storage::MIB,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc},
    thread::Builder,
    time::{Duration, Instant},
};
use trine_core::{host::ImageShortage, manifest::Image};

/// For all images of a request together. They are asked for at the same time.
const PATIENCE: Duration = Duration::from_secs(5);
/// A tag can mean another image later.
const TAG_LASTS: Duration = Duration::from_secs(600);
/// A registry that doesn't answer makes nobody wait again right away.
const TRY_AGAIN: Duration = Duration::from_secs(60);
const MOST_KNOWN: usize = 256;
const MOST_AT_ONCE: usize = 32;
/// What images usually unpack to, times what they are packed.
const UNPACKED: u64 = 3;

/// Packed bytes by digest.
pub type Layers = BTreeMap<String, u64>;
struct Known {
    asked: Instant,
    /// With the digest of the image for this computer.
    found: Option<(String, Layers)>,
}
#[derive(Default)]
pub(crate) struct Sizes(Arc<Mutex<BTreeMap<String, Known>>>);

/// What to ask the registry for.
fn name(image: &Image) -> String {
    let digest = image.digest.as_ref().map(|d| d.to_ascii_lowercase());
    digest.unwrap_or_else(|| image.tag.clone())
}
fn key(image: &Image) -> String {
    format!("{} {}", image.source(), name(image))
}
fn ask(image: &Image) -> Option<(String, Layers)> {
    let mut source = Source::within(image, PATIENCE);
    let (digest, contents) = source.manifest(&name(image)).ok()?;
    let layers = contents.layers.into_iter().map(|l| (l.digest, l.size));
    Some((digest, layers.collect()))
}
impl Sizes {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<String, Known>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
    /// Whether to ask now. Then it counts as asked, so that nobody else does.
    fn is_due(&self, image: &Image) -> bool {
        let mut known = self.lock();
        let key = key(image);
        if let Some(before) = known.get_mut(&key) {
            let lasts = match before.found {
                None => TRY_AGAIN,
                Some(_) if image.digest.is_none() => TAG_LASTS,
                Some(_) => return false,
            };
            let due = before.asked.elapsed() > lasts;
            if due {
                before.asked = Instant::now();
            }
            return due;
        }
        if known.len() >= MOST_KNOWN {
            let oldest = known.iter().min_by_key(|(_, k)| k.asked);
            let oldest = oldest.map(|(key, _)| key.clone());
            oldest.and_then(|key| known.remove(&key));
        }
        let asked = Instant::now();
        known.insert(key, Known { asked, found: None });
        true
    }
    /// An agent names the images, so only the large public registries are asked before anyone approved it.
    pub fn look_up(&self, images: &[Image], is_here: impl Fn(&Image) -> bool) {
        let (done, answers) = mpsc::channel();
        let wanted = images
            .iter()
            .filter(|i| is_known(&i.registry) && !is_here(i) && self.is_due(i))
            .take(MOST_AT_ONCE);
        for image in wanted {
            let (image, done, all) = (image.clone(), done.clone(), Self(self.0.clone()));
            // One that answers too late is known the next time.
            let _ = Builder::new().name("image sizes".into()).spawn(move || {
                if let Some(found) = ask(&image)
                    && let Some(known) = all.lock().get_mut(&key(&image))
                {
                    known.found = Some(found);
                }
                let _ = done.send(());
            });
        }
        drop(done);
        let end = Instant::now() + PATIENCE;
        while answers
            .recv_timeout(end.saturating_duration_since(Instant::now()))
            .is_ok()
        {}
    }
    /// The layers of each image that is known and not here, by the digest that it has on this computer.
    pub fn of(&self, images: &[Image], is_here: impl Fn(&Image) -> bool) -> Vec<Layers> {
        let known = self.lock();
        let mut seen = BTreeSet::new();
        let coming = images.iter().filter(|image| !is_here(image));
        let found = coming.filter_map(|image| {
            let (digest, layers) = known.get(&key(image))?.found.clone()?;
            let exact = Image {
                digest: Some(digest.clone()),
                ..image.clone()
            };
            (seen.insert(digest) && !is_here(&exact)).then_some(layers)
        });
        found.collect()
    }
}

/// The space for images, in MiB.
#[derive(Clone, Copy, Debug)]
pub struct Space {
    /// What can still be written there.
    pub left: u64,
    pub limit: u64,
    /// What the images that are here count for.
    pub taken: u64,
    /// What the limit can grow to on this server.
    pub most: u64,
    /// A container runtime downloads an image again after Trine has checked it, and unpacks it. A VM's image
    /// stays packed.
    pub containers: bool,
}
/// What is missing for these images, which are set up one after the other. It goes by what
/// `Images::provision` asks for.
pub fn shortage(images: &[Layers], space: &Space) -> Option<ImageShortage> {
    // A registry can say anything.
    let mib = |layers: &Layers| {
        let bytes = layers.values().copied().fold(0, u64::saturating_add);
        bytes.div_ceil(MIB).min(1 << 40)
    };
    let (mut kept, mut all, mut needs) = (Layers::new(), 0, vec![]);
    for image in images {
        let (packed, before) = (mib(image), mib(&kept));
        let (least, likely) = if space.containers {
            (
                4 * packed + before,
                2 * (UNPACKED + 1) * packed + UNPACKED * before,
            )
        } else {
            (2 * packed, (UNPACKED + 1) * packed + before)
        };
        needs.push((least + 64, likely + 64, space.left));
        all += packed;
        kept.extend(image.clone());
    }
    let uncounted = space.limit.saturating_sub(space.taken);
    needs.push((all, UNPACKED * all, uncounted));
    let (least, likely, left) = needs
        .into_iter()
        .max_by_key(|(least, likely, left)| {
            (least.saturating_sub(*left), likely.saturating_sub(*left))
        })
        .filter(|(_, likely, left)| likely > left)?;
    let short = likely - left;
    // The filesystem keeps some of what it gets for itself.
    let enough = (space.limit + short + short / 32).next_multiple_of(128);
    let next = enough.min(space.most - space.most % 128);
    let helps = next > space.limit + least.saturating_sub(left);
    Some(ImageShortage {
        least,
        likely,
        left,
        grow: helps.then_some((space.limit, next)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(name: &str, mib: u64) -> Layers {
        Layers::from([(name.into(), mib * MIB)])
    }
    const SMALL: Space = Space {
        left: 2000,
        limit: 2560,
        taken: 0,
        most: 20000,
        containers: true,
    };

    #[test]
    fn what_surely_needs_more_is_told_from_what_probably_does() {
        assert_eq!(shortage(&[], &SMALL), None);
        assert_eq!(shortage(&[image("a", 200)], &SMALL), None);
        // 4 * 300 + 64 is the least. Unpacked to three times as much it takes 8 * 300 + 64.
        let close = shortage(&[image("a", 300)], &SMALL).unwrap();
        assert_eq!((close.least, close.likely), (1264, 2464));
        assert_eq!(close.grow, Some((2560, 3072)));
        let never = shortage(&[image("a", 600)], &SMALL).unwrap();
        assert!(never.least > never.left, "{never:?}");
        // A VM's image takes less, as nothing downloads it twice.
        let vm = Space {
            containers: false,
            ..SMALL
        };
        assert_eq!(shortage(&[image("a", 300)], &vm), None);
    }
    #[test]
    fn images_share_their_layers_and_come_after_one_another() {
        let (first, second) = (image("a", 200), image("b", 200));
        assert_eq!(shortage(std::slice::from_ref(&first), &SMALL), None);
        let both = shortage(&[first.clone(), second], &SMALL).unwrap();
        assert_eq!((both.least, both.likely), (1064, 2264));
        let shared = [first.clone(), first.clone(), image("c", 1)];
        let third = shortage(&shared, &Space { left: 600, ..SMALL }).unwrap();
        // The second still asks for all of its own, and it counts once from then on.
        assert_eq!(third.least, 4 * 200 + 200 + 64);
    }
    #[test]
    fn the_way_out_is_one_that_works_on_this_server() {
        let image = [image("a", 600)];
        let grown = shortage(&image, &SMALL).unwrap().grow.unwrap().1;
        let more = Space {
            limit: grown,
            left: SMALL.left + (grown - SMALL.limit) * 63 / 64,
            ..SMALL
        };
        assert_eq!(shortage(&image, &more), None);
        // Less than it probably takes is still worth a try. Less than it surely takes isn't.
        let tight = |most| shortage(&image, &Space { most, ..SMALL }).unwrap().grow;
        assert_eq!(tight(3900), Some((2560, 3840)));
        assert_eq!(tight(2900), None);
    }
    #[test]
    fn nobody_waits_twice_for_a_registry_that_is_silent() {
        let sizes = Sizes::default();
        let image = |text: &str| Image::parse(text).unwrap();
        let other = image("registry.example.org/a/b:1");
        sizes.look_up(std::slice::from_ref(&other), |_| false);
        assert!(sizes.lock().is_empty(), "an agent could name any host");
        let known = image("docker.io/a/b:1");
        assert!(sizes.is_due(&known));
        assert!(!sizes.is_due(&known));
        assert!(sizes.of(std::slice::from_ref(&known), |_| false).is_empty());
        let found = Some(("sha256:1".into(), Layers::from([("x".into(), 1)])));
        sizes.lock().get_mut(&key(&known)).unwrap().found = found;
        let twice = [known.clone(), known.clone()];
        assert_eq!(sizes.of(&twice, |_| false).len(), 1);
        // A tag is known to be here only once its digest is.
        assert!(sizes.of(&twice, |i| i.digest.is_some()).is_empty());
        for n in 0..2 * MOST_KNOWN {
            sizes.is_due(&image(&format!("docker.io/a/b:{n}")));
        }
        assert!(sizes.lock().len() <= MOST_KNOWN);
    }
}
