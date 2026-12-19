use super::*;
use std::os::unix::fs::PermissionsExt;

#[test]
fn env_holds_exactly_the_fixture_home_and_the_system_path() {
    let f = Fixture::new();
    assert_eq!(
        f.env(),
        HashMap::from([
            (
                "HOME".to_owned(),
                f.home.path().to_str().unwrap().to_owned()
            ),
            ("PATH".to_owned(), "/usr/bin:/bin".to_owned()),
        ])
    );
}

#[test]
fn drop_makes_the_read_only_snapshot_removable() {
    let f = Fixture::new();
    let installed = f.install(&f.package("example"));
    let snapshot = f.service().package_path(&installed.digest);
    let mode = fs::metadata(&snapshot).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o555, "installation leaves the snapshot read-only");
    let home = f.home.path().to_owned();
    drop(f);
    assert!(!home.exists(), "the temporary home must be removed on drop");
}
