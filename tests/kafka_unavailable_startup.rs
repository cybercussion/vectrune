#![cfg(not(target_arch = "wasm32"))]

#[path = "support/native_package.rs"]
mod native_package;

use std::{fs, process::Command};

#[test]
fn cli_rejects_unapproved_native_packages_in_single_and_grouped_apps() {
    let dir = tempfile::tempdir().unwrap();
    let _package = native_package::install(dir.path(), "kafka", native_package::KAFKA);
    let home = tempfile::tempdir().unwrap();
    let kafka = dir.path().join("kafka.rune");
    let other = dir.path().join("other.rune");
    fs::write(&kafka, "import \"pkg:kafka\"\n@App\ntype = REST\nport = 0\n@Kafka/orders\nsecurity = plaintext\nbootstrap_servers = \"127.0.0.1:9092\"\ndelivery_timeout_ms = 10000\n").unwrap();
    fs::write(&other, "@App\ntype = REST\nport = 0\n").unwrap();
    for secondary in [false, true] {
        let mut command = Command::new(assert_cmd::cargo::cargo_bin!("vectrune"));
        command.env("HOME", home.path()).current_dir(dir.path());
        if secondary {
            command
                .arg("other.rune")
                .arg("--secondary-app")
                .arg("kafka.rune");
        } else {
            command.arg("kafka.rune");
        }
        let output = command.output().unwrap();
        assert!(!output.status.success());
        let expected = "requires project approval";
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(expected),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn inspection_still_allows_kafka_declarations() {
    let dir = tempfile::tempdir().unwrap();
    let _package = native_package::install(dir.path(), "kafka", native_package::KAFKA);
    let kafka = dir.path().join("kafka.rune");
    fs::write(
        &kafka,
        "import \"pkg:kafka\"\n@App\ntype = REST\nport = 0\n@Kafka/orders\nsecurity = plaintext\n",
    )
    .unwrap();
    let output = Command::new(assert_cmd::cargo::cargo_bin!("vectrune"))
        .arg(&kafka)
        .args(["-o", "json"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
