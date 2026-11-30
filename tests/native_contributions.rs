#![cfg(not(target_arch = "wasm32"))]

use rune_runtime::native::contributions::Contributions;
use serde_json::{json, Value};

fn parse(value: Value) -> anyhow::Result<Contributions> {
    Contributions::parse(value, &["App".into()], &["sample.reserved".into()])
}

#[test]
fn validates_generic_contributions_and_collisions() {
    let valid = json!({
        "version": 1,
        "owner": "sample",
        "sections": ["Sample"],
        "actions": ["sample.publish"]
    });
    let result = parse(valid.clone()).unwrap();
    assert_eq!(result.sections, ["Sample"]);
    assert_eq!(result.actions, ["sample.publish"]);

    for (field, invalid) in [
        ("version", json!(2)),
        ("execution", json!(2)),
        ("owner", json!("Invalid")),
        ("sections", json!(["App"])),
        ("sources", json!(["Unknown"])),
        ("sources", json!(["Sample", "Sample"])),
        ("sections", json!(["Sample", "Sample"])),
        ("sections", json!(["bad/name"])),
        ("actions", json!(["sample.reserved"])),
        ("actions", json!(["sample.publish", "sample.publish"])),
        ("actions", json!(["respond"])),
        ("actions", json!(["extension.describe"])),
        ("actions", json!(["extension.execute"])),
        ("actions", json!(["background.work"])),
        ("actions", json!(vec!["sample.publish"; 65])),
    ] {
        let mut value = valid.clone();
        value[field] = invalid;
        assert!(parse(value).is_err(), "{field}");
    }
    let mut unknown = valid;
    unknown["approval"] = json!(true);
    assert!(parse(unknown).is_err());
}

#[tokio::test]
async fn discovers_contributions_only_from_an_explicit_worker() {
    use rune_runtime::native::worker::NativeExtensionWorker;
    use std::process::Command;

    let dir = tempfile::tempdir().unwrap();
    let library = dir.path().join(format!(
        "{}fixture{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    ));
    let output = Command::new("rustc")
        .args(["--crate-type", "cdylib", "--edition", "2021"])
        .arg("tests/fixtures/native_extension.rs")
        .arg("-o")
        .arg(&library)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let (mut worker, _) = unsafe {
        NativeExtensionWorker::start(library, json!({}))
            .await
            .unwrap()
    };
    let contributions = Contributions::discover(&worker, &["App".into()], &[])
        .await
        .unwrap();
    assert_eq!(contributions.owner, "kafka");
    assert_eq!(contributions.sections, ["Kafka"]);
    assert!(Contributions::discover(&worker, &["Kafka".into()], &[])
        .await
        .is_err());
    worker.shutdown().await.unwrap();
}

#[tokio::test]
#[ignore = "loads an operator-supplied native library"]
async fn discovers_an_external_extension() {
    use rune_runtime::native::worker::NativeExtensionWorker;
    use std::{env, path::PathBuf};

    let library = PathBuf::from(env::var_os("VECTRUNE_TEST_EXTENSION_LIBRARY").unwrap());
    assert!(library.is_absolute());
    let (mut worker, _) = unsafe {
        NativeExtensionWorker::start(library, json!({}))
            .await
            .unwrap()
    };
    let contributions = Contributions::discover(&worker, &["App".into()], &[])
        .await
        .unwrap();
    assert_eq!(
        contributions.owner,
        env::var("VECTRUNE_TEST_EXTENSION_OWNER").unwrap()
    );
    assert!(contributions
        .sections
        .contains(&env::var("VECTRUNE_TEST_EXTENSION_SECTION").unwrap()));
    assert!(contributions
        .actions
        .contains(&env::var("VECTRUNE_TEST_EXTENSION_ACTION").unwrap()));
    worker.shutdown().await.unwrap();
}
