#![cfg(all(not(target_arch = "wasm32"), unix))]

use rune_runtime::native::approval::{approve, inspect, resolve, revoke};
use std::fs;

#[test]
fn approvals_are_project_scoped_and_invalidated_by_changes() {
    let home = tempfile::tempdir().unwrap();
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let library = first.path().join("connector");
    fs::write(&library, b"library one").unwrap();
    let (_, hash) = inspect(&library).unwrap();
    assert!(resolve(home.path(), first.path(), "sample").is_err());
    assert!(approve(
        home.path(),
        first.path(),
        "sample",
        &library,
        &"0".repeat(64)
    )
    .is_err());
    approve(home.path(), first.path(), "sample", &library, &hash).unwrap();
    assert_eq!(
        resolve(home.path(), first.path(), "sample").unwrap().sha256,
        hash
    );
    assert!(resolve(home.path(), second.path(), "sample").is_err());
    assert!(resolve(home.path(), first.path(), "different-owner").is_err());
    fs::write(&library, b"library two").unwrap();
    assert!(resolve(home.path(), first.path(), "sample").is_err());
    let (_, new_hash) = inspect(&library).unwrap();
    approve(home.path(), first.path(), "sample", &library, &new_hash).unwrap();
    revoke(home.path(), first.path(), "sample").unwrap();
    assert!(resolve(home.path(), first.path(), "sample").is_err());
}

#[test]
fn refuses_project_controlled_or_non_private_approval_store() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    let project = home.path().join("project");
    fs::create_dir(&project).unwrap();
    let library = project.join("connector");
    fs::write(&library, b"library").unwrap();
    let (_, hash) = inspect(&library).unwrap();
    assert!(approve(home.path(), home.path(), "sample", &library, &hash).is_err());
    fs::create_dir(home.path().join(".vectrune")).unwrap();
    fs::set_permissions(
        home.path().join(".vectrune"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    assert!(approve(home.path(), &project, "sample", &library, &hash).is_err());
}

#[test]
fn rejects_symlinked_or_non_private_store_and_records() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let library = project.path().join("connector");
    fs::write(&library, b"library").unwrap();
    let (_, hash) = inspect(&library).unwrap();
    symlink(other.path(), home.path().join(".vectrune")).unwrap();
    assert!(approve(home.path(), project.path(), "sample", &library, &hash).is_err());
    fs::remove_file(home.path().join(".vectrune")).unwrap();
    approve(home.path(), project.path(), "sample", &library, &hash).unwrap();
    let directory = home.path().join(".vectrune/native-approvals");
    let record = fs::read_dir(&directory)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::set_permissions(&record, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(resolve(home.path(), project.path(), "sample").is_err());
    fs::remove_file(&record).unwrap();
    symlink(&library, &record).unwrap();
    assert!(resolve(home.path(), project.path(), "sample").is_err());
}
