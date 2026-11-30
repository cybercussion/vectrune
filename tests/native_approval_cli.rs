#![cfg(all(not(target_arch = "wasm32"), unix))]

use std::{fs, process::Command};

#[test]
fn operator_can_inspect_approve_check_and_revoke() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let library = project.path().join("connector");
    fs::write(&library, b"example library").unwrap();
    let executable = assert_cmd::cargo::cargo_bin!("vectrune");
    let run = |args: &[&str]| {
        Command::new(executable)
            .env("HOME", home.path())
            .args(args)
            .output()
            .unwrap()
    };
    let path = library.to_str().unwrap();
    let project = project.path().to_str().unwrap();
    let inspected = run(&["native", "inspect", path]);
    assert!(inspected.status.success());
    let output = String::from_utf8(inspected.stdout).unwrap();
    let digest = output
        .lines()
        .last()
        .unwrap()
        .strip_prefix("sha256: ")
        .unwrap();
    assert!(!run(&[
        "native",
        "status",
        "--package",
        "sample",
        "--project",
        project
    ])
    .status
    .success());
    let approved = run(&[
        "native",
        "approve",
        path,
        "--sha256",
        digest,
        "--package",
        "sample",
        "--project",
        project,
    ]);
    assert!(
        approved.status.success(),
        "{}",
        String::from_utf8_lossy(&approved.stderr)
    );
    assert!(String::from_utf8_lossy(&approved.stderr).contains("unsandboxed"));
    assert!(run(&[
        "native",
        "status",
        "--package",
        "sample",
        "--project",
        project
    ])
    .status
    .success());
    assert!(run(&[
        "native",
        "revoke",
        "--package",
        "sample",
        "--project",
        project
    ])
    .status
    .success());
    assert!(!run(&[
        "native",
        "status",
        "--package",
        "sample",
        "--project",
        project
    ])
    .status
    .success());
}
