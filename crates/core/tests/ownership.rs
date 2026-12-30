//! Read-only checks against real distribution databases in isolated QA roots.
use std::path::Path;
use verity_core::linux::check_ownership;

#[test]
#[ignore = "Requires a populated pacman, dpkg or rpm package database"]
fn real_database() -> anyhow::Result<()> {
    let owned = std::env::var("VERITY_TEST_OWNED")?;
    let managed = Path::new(&owned);
    assert!(managed.starts_with("/usr/"));
    let dir = tempfile::tempdir()?;
    let absent = dir.path().join("new path").join("Test.AppImage");
    check_ownership(&absent)?;
    std::fs::create_dir(absent.parent().unwrap())?;
    std::fs::write(&absent, b"fixture")?;
    check_ownership(&absent)?;
    let reason = check_ownership(managed).unwrap_err().to_string();
    assert!(reason.contains("package owns"), "{reason}");
    println!(
        "PASS package owner of {owned} preserved, unowned existing and absent paths distinguished"
    );
    Ok(())
}
