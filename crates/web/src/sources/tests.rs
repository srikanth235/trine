use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};

fn peer() -> IpAddr {
    "192.0.2.7".parse().unwrap()
}

#[test]
fn timed_blocks_end_even_while_the_same_policy_is_loaded() {
    let db = Snapshot::default();
    let mut g = Gateway::default();
    g.blocks.insert("192.0.2.0/24".into(), 100);
    assert_eq!(db.allowed(&g, peer(), 99), Ok(false));
    assert_eq!(db.allowed(&g, peer(), 100), Ok(true));
    g.sources.deny.push("2001:db8::/32".into());
    assert_eq!(
        db.allowed(&g, "2001:db8::a".parse().unwrap(), 100),
        Ok(false)
    );
}

#[test]
fn lookup_prefers_longest_match_and_preserves_ip_families() {
    let raw = b"# test\n192.0.0.0/8,AU\n192.0.2.0/24,GB\n192.0.2.7,US\n2001:db8::/32,CA\n";
    let table = Prefixes::parse(raw.to_vec(), true).unwrap();
    assert_eq!(table.lookup(peer()), Some("US"));
    assert_eq!(table.lookup("192.0.2.6".parse().unwrap()), Some("GB"));
    assert_eq!(table.lookup("192.1.2.6".parse().unwrap()), Some("AU"));
    assert_eq!(table.lookup("2001:db8::1".parse().unwrap()), Some("CA"));
    assert_eq!(table.lookup("2001:db9::1".parse().unwrap()), None);
    for bad in [
        "",
        "random,US",
        "10.0.0.0/8,uk",
        "10.1.0.0/8,GB",
        "::1,GB\n::1,US",
    ] {
        assert!(Prefixes::parse(bad.as_bytes().to_vec(), true).is_err());
    }
}

#[test]
fn reload_fails_closed_only_for_the_app_using_a_bad_feed() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("reputation.txt");
    let mut g = Gateway::default();
    g.sources.reputation = true;
    let db = Snapshot::default().read(dir.path());
    assert_eq!(db.allowed(&g, peer(), 0), Err(()));
    fs::write(&file, "192.0.2.0/24 # example\n2001:db8::12").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    let db = db.read(dir.path());
    assert_eq!(db.allowed(&g, peer(), 0), Ok(false));
    assert_eq!(
        db.allowed(&g, "2001:db8::12".parse().unwrap(), 0),
        Ok(false)
    );
    let next = dir.path().join("replacement");
    fs::write(&next, "192.0.2.16").unwrap();
    fs::set_permissions(&next, fs::Permissions::from_mode(0o644)).unwrap();
    fs::rename(&next, &file).unwrap();
    let db = db.read(dir.path());
    assert_eq!(db.allowed(&g, peer(), 0), Ok(true));
    fs::set_permissions(&file, fs::Permissions::from_mode(0o666)).unwrap();
    // Exercise a filesystem whose change time didn't advance during chmod.
    let mut db = db;
    db.reputation.stamp.as_mut().unwrap().changed = stamp(&fs::metadata(&file).unwrap()).changed;
    assert_eq!(db.read(dir.path()).allowed(&g, peer(), 0), Err(()));
    fs::rename(&file, &next).unwrap();
    symlink(&next, &file).unwrap();
    let db = db.read(dir.path());
    assert_eq!(db.allowed(&g, peer(), 0), Err(()));
    assert_eq!(db.allowed(&Gateway::default(), peer(), 0), Ok(true));
}

#[test]
fn country_allowlists_reject_unknowns_and_missing_data_is_not_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let mut g = Gateway::default();
    g.sources.deny_countries.push("GB".into());
    let db = Snapshot::default().read(dir.path());
    assert_eq!(db.allowed(&g, peer(), 0), Err(()));
    let file = dir.path().join("countries.txt");
    fs::write(&file, "192.0.2.0/24,GB").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    let db = db.read(dir.path());
    let unknown = "::1".parse().unwrap();
    assert_eq!(db.allowed(&g, peer(), 0), Ok(false));
    assert_eq!(db.allowed(&g, unknown, 0), Ok(true));
    g.sources.allow_countries = std::mem::take(&mut g.sources.deny_countries);
    assert_eq!(db.allowed(&g, peer(), 0), Ok(true));
    assert_eq!(db.allowed(&g, unknown, 0), Ok(false));
    fs::write(dir.path().join("country.mmdb"), "invalid").unwrap();
    assert_eq!(db.read(dir.path()).allowed(&g, peer(), 0), Err(()));
}
