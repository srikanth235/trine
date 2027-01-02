use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};

#[test]
fn limit_files_are_bounded_whole_ext4_groups() {
    assert_eq!(parse("2048\n").unwrap(), 2048);
    for bad in [
        "",
        "+1024",
        "0",
        "-2048",
        "2048 2048",
        "500",
        "1025",
        "1048704",
        "18446744073709551615",
        "1024                             ",
    ] {
        assert!(parse(bad).is_err(), "{bad}");
    }
    assert_eq!(initial(160), 1024);
    assert_eq!(initial(8100), 1920);
    assert_eq!(initial(16 * 1024), 4096);
    assert_eq!(initial(32 * 1024), IMAGE_CACHE_MIB);
}

#[test]
fn neither_a_link_nor_a_public_file_can_supply_a_limit() {
    let root = tempfile::tempdir().unwrap();
    let plain = root.path().join("file");
    fs::write(&plain, b"2048\n").unwrap();
    fs::set_permissions(&plain, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(open(&plain, false).is_err());
    fs::set_permissions(&plain, fs::Permissions::from_mode(0o600)).unwrap();
    let config = root.path().join(LIMIT);
    symlink(&plain, &config).unwrap();
    assert!(configured(root.path()).is_err());
    fs::remove_file(&config).unwrap();
    fs::hard_link(&plain, &config).unwrap();
    assert!(configured(root.path()).is_err());
    assert_eq!(fs::read(&plain).unwrap(), b"2048\n");
}

#[test]
fn a_regular_directory_never_verifies_as_an_image_quota() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    fs::create_dir(dir.join(TARGET)).unwrap();
    fs::write(dir.join(TARGET).join("precious"), b"saved").unwrap();
    assert!(verify(dir, 2048).is_err());
    assert!(prepare(dir, 2048).is_err());
    assert_eq!(
        fs::read(dir.join(TARGET).join("precious")).unwrap(),
        b"saved"
    );
    assert!(!dir.join(DISK).exists());
}
#[test]
#[ignore = "needs root and a loop device"]
fn a_limit_that_a_shortage_names_makes_the_images_fit() {
    use crate::{Layers, shortage, storage::for_images};
    let root = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let state = root.path().canonicalize().unwrap();
    set_limit(&state, 1024).unwrap();
    prepare(&state, 1024).unwrap();
    fs::create_dir(storage::image_dir(&state)).unwrap();
    let image = [Layers::from([("sha256:a".into(), 130 << 20)])];
    let missing = || shortage(&image, &for_images(&state, &[], true).unwrap());
    let before = missing().unwrap();
    assert!(before.least > before.left, "{before:?}");
    let (now, next) = before.grow.unwrap();
    assert_eq!(now, 1024);
    // Some containers may not grow one that is in use. What that leaves can be used, and grows without its mount.
    let file = File::options().write(true).open(state.join(DISK)).unwrap();
    file.set_len(next * MIB).unwrap();
    usable(&state).unwrap();
    assert!(verify(&state, now).is_err() && verify(&state, next).is_err());
    release(&state).unwrap();
    set_limit(&state, next).unwrap();
    prepare(&state, next).unwrap();
    let after = missing();
    release(&state).unwrap();
    assert_eq!(after, None, "{before:?}");
}
