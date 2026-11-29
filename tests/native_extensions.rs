#![cfg(not(target_arch = "wasm32"))]

use rune_runtime::native_actions::{ActionDeclaration, ActionPlan};
use rune_runtime::native_extension_worker::NativeExtensionWorker;
use rune_runtime::native_extensions::{InitializationError, InvocationError, NativeExtension};
use rune_runtime::service_supervisor::{FailurePolicy, Supervisor, TaskOutcome};
use serde_json::json;
use std::time::Duration;
use std::{path::PathBuf, process::Command};

fn library(dir: &tempfile::TempDir, config: Option<&str>) -> PathBuf {
    let path = dir.path().join(format!(
        "{}fixture{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    ));
    let mut command = Command::new("rustc");
    command.args(["--crate-type", "cdylib", "--edition", "2021"]);
    if let Some(config) = config {
        command.args(["--cfg", config]);
    }
    let output = command
        .arg("tests/fixtures/native_extension.rs")
        .arg("-o")
        .arg(&path)
        .output()
        .expect("run rustc");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    path
}

fn declaration(owner: &str, actions: &[&str]) -> ActionDeclaration {
    ActionDeclaration {
        owner: owner.into(),
        actions: actions.iter().map(|name| (*name).into()).collect(),
    }
}

#[test]
fn action_plan_rejects_conflicts_before_loading_libraries() {
    for declarations in [
        vec![declaration("one", &["sample.publish", "sample.publish"])],
        vec![
            declaration("one", &["sample.publish"]),
            declaration("two", &["sample.publish"]),
        ],
        vec![
            declaration("one", &["sample.publish"]),
            declaration("one", &["other.publish"]),
        ],
        vec![declaration("one", &["memory.set"])],
        vec![declaration("one", &["invalid"])],
        vec![declaration("one", &["sample.invalid.extra"])],
        vec![declaration("one", &[])],
        vec![declaration("../owner", &["sample.publish"])],
    ] {
        assert!(ActionPlan::compile(&declarations, &[]).is_err());
    }
    assert!(ActionPlan::compile(
        &[declaration("one", &["sample.publish"])],
        &["sample.publish".into()]
    )
    .is_err());
}

#[tokio::test(flavor = "current_thread")]
async fn action_registry_routes_calls_and_propagates_failures() {
    let dir = tempfile::tempdir().unwrap();
    let path = library(&dir, None);
    let plan = ActionPlan::compile(
        &[declaration("sample", &["sample.publish", "sample.fail"])],
        &[],
    )
    .unwrap();
    let mut registry = plan.into_registry();
    assert!(registry
        .invoke("sample.publish", json!({}))
        .await
        .unwrap_err()
        .to_string()
        .contains("not all"));
    let (worker, _) = unsafe { NativeExtensionWorker::start(path, json!({})).await.unwrap() };
    if let Err((error, mut worker)) = registry.attach("sample", worker) {
        worker.shutdown().await.unwrap();
        panic!("attach failed: {error}");
    }
    assert_eq!(
        registry
            .invoke("sample.publish", json!({"message":"hello"}))
            .await
            .unwrap(),
        json!({"accepted":true})
    );
    let error = registry
        .invoke("sample.fail", json!(null))
        .await
        .unwrap_err();
    assert_eq!(
        error.downcast_ref::<InvocationError>().unwrap().0.status,
        17
    );
    assert!(!format!("{error:?}").contains("private invocation detail"));
    assert!(registry
        .invoke("sample.unknown", json!(null))
        .await
        .is_err());
    registry.shutdown().await.unwrap();
    registry.shutdown().await.unwrap();
    assert!(registry.invoke("sample.publish", json!({})).await.is_err());
}

#[tokio::test]
async fn rejected_worker_remains_available_for_explicit_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let path = library(&dir, None);
    let plan = ActionPlan::compile(&[declaration("sample", &["sample.publish"])], &[]).unwrap();
    let mut registry = plan.into_registry();
    let (worker, _) = unsafe { NativeExtensionWorker::start(path, json!({})).await.unwrap() };
    let (error, mut worker) = match registry.attach("wrong", worker) {
        Err(pair) => pair,
        Ok(()) => panic!("unexpected attachment"),
    };
    assert!(error.to_string().contains("unknown extension owner"));
    worker.shutdown().await.unwrap();
    registry.shutdown().await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn action_shutdown_closes_all_workers_and_can_be_retried() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let first_path = library(&first, None);
    let second_path = library(&second, None);
    unsafe {
        let observer = libloading::Library::new(&second_path).unwrap();
        let destroyed: libloading::Symbol<unsafe extern "C" fn() -> usize> =
            observer.get(b"fixture_destroyed\0").unwrap();
        let plan = ActionPlan::compile(
            &[
                declaration("first", &["sample.slow"]),
                declaration("second", &["other.work"]),
            ],
            &[],
        )
        .unwrap();
        let mut registry = plan.into_registry();
        for (owner, path) in [("first", first_path), ("second", second_path)] {
            let (worker, _) = NativeExtensionWorker::start(path, json!({})).await.unwrap();
            if let Err((error, mut worker)) = registry.attach(owner, worker) {
                worker.shutdown().await.unwrap();
                panic!("attach failed: {error}");
            }
        }
        assert!(tokio::time::timeout(
            Duration::from_millis(100),
            registry.invoke("sample.slow", json!(null))
        )
        .await
        .is_err());
        assert!(
            tokio::time::timeout(Duration::from_millis(100), registry.shutdown())
                .await
                .is_err()
        );
        assert_eq!(
            destroyed(),
            1,
            "idle worker must close while another is busy"
        );
        assert!(registry.invoke("other.work", json!(null)).await.is_err());
        tokio::time::timeout(Duration::from_secs(3), registry.shutdown())
            .await
            .unwrap()
            .unwrap();
    }
}

#[test]
fn calls_are_stateful_and_failures_are_explicit() {
    let dir = tempfile::tempdir().unwrap();
    let path = library(&dir, None);
    let (mut extension, init) = unsafe { NativeExtension::load(&path, &json!({})).unwrap() };
    assert_eq!(init.status, 0);
    assert_eq!(init.body, json!({}));
    assert_eq!(
        extension.invoke(&json!("increment")).unwrap().body,
        json!(1)
    );
    assert_eq!(
        extension.invoke(&json!("increment")).unwrap().body,
        json!(2)
    );
    let failure = extension.invoke(&json!("fail")).unwrap_err();
    assert!(failure.to_string().contains("status 17"));
    assert!(!failure.to_string().contains("private invocation detail"));
    assert!(!format!("{failure:?}").contains("private invocation detail"));
    let response = &failure.downcast_ref::<InvocationError>().unwrap().0;
    assert_eq!(response.status, 17);
    assert_eq!(
        response.body,
        json!({"message": "private invocation detail"})
    );
    let negative = extension.invoke(&json!("negative-error")).unwrap_err();
    assert_eq!(
        negative.downcast_ref::<InvocationError>().unwrap().0.status,
        -1
    );
    assert!(extension
        .invoke(&json!("invalid-error"))
        .unwrap_err()
        .to_string()
        .contains("JSON"));
    assert!(extension
        .invoke(&json!("invalid"))
        .unwrap_err()
        .to_string()
        .contains("JSON"));
    assert!(extension
        .invoke(&json!("null"))
        .unwrap_err()
        .to_string()
        .contains("null"));
    assert!(extension
        .invoke(&json!("oversized"))
        .unwrap_err()
        .to_string()
        .contains("exceeds"));
    assert_eq!(
        extension.invoke(&json!("increment")).unwrap().body,
        json!(3)
    );
}

#[tokio::test]
async fn invocation_failure_is_reported_by_supervisor() {
    let dir = tempfile::tempdir().unwrap();
    let path = library(&dir, None);
    let mut supervisor = Supervisor::new();
    supervisor
        .spawn("extension", FailurePolicy::default(), move |_| async move {
            let (mut extension, _) = unsafe { NativeExtension::load(&path, &json!({}))? };
            extension.invoke(&json!("fail"))?;
            Ok(())
        })
        .unwrap();
    let event = supervisor.next_event().await;
    assert_eq!(event.policy, FailurePolicy::StopService);
    match event.outcome {
        TaskOutcome::Failed(error) => {
            assert_eq!(
                error.downcast_ref::<InvocationError>().unwrap().0.status,
                17
            );
            assert!(!format!("{error:?}").contains("private invocation detail"));
        }
        other => panic!("expected failure, got {other:?}"),
    }
}

#[tokio::test(flavor = "current_thread")]
async fn worker_serializes_calls_and_cleans_up_on_its_owner_thread() {
    let dir = tempfile::tempdir().unwrap();
    let path = library(&dir, None);
    unsafe {
        let observer = libloading::Library::new(&path).unwrap();
        let destroyed: libloading::Symbol<unsafe extern "C" fn() -> usize> =
            observer.get(b"fixture_destroyed\0").unwrap();
        let wrong_thread: libloading::Symbol<unsafe extern "C" fn() -> usize> =
            observer.get(b"fixture_wrong_thread\0").unwrap();
        let (mut worker, init) = NativeExtensionWorker::start(path, json!({})).await.unwrap();
        assert_eq!(init.status, 0);
        assert_eq!(
            worker.invoke(json!("increment")).await.unwrap().body,
            json!(1)
        );
        let failure = worker.invoke(json!("fail")).await.unwrap_err();
        assert_eq!(
            failure.downcast_ref::<InvocationError>().unwrap().0.status,
            17
        );
        assert_eq!(
            worker.invoke(json!("increment")).await.unwrap().body,
            json!(2)
        );
        worker.shutdown().await.unwrap();
        worker.shutdown().await.unwrap();
        assert_eq!(destroyed(), 1);
        assert_eq!(wrong_thread(), 0);
        assert!(worker.invoke(json!("increment")).await.is_err());
    }
}

#[tokio::test(flavor = "current_thread")]
async fn worker_cancellation_does_not_stop_a_native_call_or_block_runtime() {
    let dir = tempfile::tempdir().unwrap();
    let path = library(&dir, None);
    unsafe {
        let observer = libloading::Library::new(&path).unwrap();
        let started: libloading::Symbol<unsafe extern "C" fn() -> usize> =
            observer.get(b"fixture_started\0").unwrap();
        let destroyed: libloading::Symbol<unsafe extern "C" fn() -> usize> =
            observer.get(b"fixture_destroyed\0").unwrap();
        let wrong_thread: libloading::Symbol<unsafe extern "C" fn() -> usize> =
            observer.get(b"fixture_wrong_thread\0").unwrap();
        let (mut worker, _) = NativeExtensionWorker::start(path, json!({})).await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(100), worker.invoke(json!("slow")))
                .await
                .is_err()
        );
        assert_eq!(started(), 1);
        assert!(
            tokio::time::timeout(Duration::from_millis(30), worker.invoke(json!("increment")))
                .await
                .is_err()
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(30), worker.shutdown())
                .await
                .is_err()
        );
        assert_eq!(destroyed(), 0);
        tokio::time::timeout(Duration::from_secs(3), worker.shutdown())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(started(), 1, "cancelled queued request must not execute");
        assert_eq!(destroyed(), 1);
        assert_eq!(wrong_thread(), 0);
    }
}

#[tokio::test]
async fn worker_reports_initialization_failure() {
    let dir = tempfile::tempdir().unwrap();
    let path = library(&dir, None);
    let error = match unsafe { NativeExtensionWorker::start(path, json!("fail")).await } {
        Ok(_) => panic!("expected initialization failure"),
        Err(error) => error,
    };
    assert_eq!(
        error
            .downcast_ref::<InitializationError>()
            .unwrap()
            .0
            .status,
        12
    );
    assert!(!format!("{error:?}").contains("private error"));
}

#[tokio::test(flavor = "current_thread")]
async fn cancelled_start_and_dropped_worker_release_instances() {
    let dir = tempfile::tempdir().unwrap();
    let path = library(&dir, None);
    unsafe {
        let observer = libloading::Library::new(&path).unwrap();
        let destroyed: libloading::Symbol<unsafe extern "C" fn() -> usize> =
            observer.get(b"fixture_destroyed\0").unwrap();
        let wrong_thread: libloading::Symbol<unsafe extern "C" fn() -> usize> =
            observer.get(b"fixture_wrong_thread\0").unwrap();

        assert!(tokio::time::timeout(
            Duration::from_millis(50),
            NativeExtensionWorker::start(path.clone(), json!("slow-init"))
        )
        .await
        .is_err());
        tokio::time::timeout(Duration::from_secs(3), async {
            while destroyed() != 1 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        let (worker, _) = NativeExtensionWorker::start(path, json!({})).await.unwrap();
        drop(worker);
        tokio::time::timeout(Duration::from_secs(3), async {
            while destroyed() != 2 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(wrong_thread(), 0);
    }
}

#[test]
fn initialization_failure_does_not_display_response_implicitly() {
    let dir = tempfile::tempdir().unwrap();
    let path = library(&dir, None);
    let error = match unsafe { NativeExtension::load(&path, &json!("fail")) } {
        Ok(_) => panic!("expected initialization failure"),
        Err(error) => error,
    };
    assert!(error.to_string().contains("status 12"));
    assert!(!error.to_string().contains("private error"));
    assert!(!format!("{error:?}").contains("private error"));
    assert_eq!(
        error.downcast_ref::<InitializationError>().unwrap().0.body,
        json!({"message": "private error"})
    );
}

#[test]
fn releases_buffers_and_instances_even_on_invalid_responses() {
    let dir = tempfile::tempdir().unwrap();
    let path = library(&dir, None);
    // Keep an independent handle open to inspect fixture counters after drops.
    unsafe {
        let observer = libloading::Library::new(&path).unwrap();
        let freed: libloading::Symbol<unsafe extern "C" fn() -> usize> =
            observer.get(b"fixture_freed\0").unwrap();
        let destroyed: libloading::Symbol<unsafe extern "C" fn() -> usize> =
            observer.get(b"fixture_destroyed\0").unwrap();

        assert!(NativeExtension::load(&path, &json!("invalid-init")).is_err());
        assert_eq!(freed(), 1);
        assert_eq!(destroyed(), 1);
        assert!(NativeExtension::load(&path, &json!("null-instance")).is_err());
        assert_eq!(freed(), 2);
        assert_eq!(destroyed(), 1);
        let (mut instance, _) = NativeExtension::load(&path, &json!({})).unwrap();
        assert!(instance.invoke(&json!("invalid")).is_err());
        assert!(instance.invoke(&json!("oversized")).is_err());
        assert!(instance.invoke(&json!("null")).is_err());
        drop(instance);
        assert_eq!(freed(), 5);
        assert_eq!(destroyed(), 2);
    }
}

#[test]
fn rejects_unknown_abi_and_missing_symbols() {
    let dir = tempfile::tempdir().unwrap();
    let path = library(&dir, Some("wrong_version"));
    let error = match unsafe { NativeExtension::load(&path, &json!({})) } {
        Ok(_) => panic!("expected ABI mismatch"),
        Err(error) => error,
    };
    assert!(error.to_string().contains("ABI version 2"));

    let other = tempfile::tempdir().unwrap();
    let path = library(&other, Some("missing_invoke"));
    let error = match unsafe { NativeExtension::load(&path, &json!({})) } {
        Ok(_) => panic!("expected missing symbol"),
        Err(error) => error,
    };
    assert!(error.to_string().contains("missing invoke symbol"));
}

#[cfg(unix)]
#[test]
fn c_library_uses_the_header() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(format!(
        "{}fixture{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    ));
    let shared_flag = if cfg!(target_os = "macos") {
        "-dynamiclib"
    } else {
        "-shared"
    };
    let output = Command::new("cc")
        .args([
            "-std=c11",
            shared_flag,
            "-fPIC",
            "tests/fixtures/native_extension.c",
            "-o",
        ])
        .arg(&path)
        .output()
        .expect("run C compiler");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let (mut extension, _) = unsafe { NativeExtension::load(&path, &json!({})).unwrap() };
    let result = extension.invoke(&json!({"action": "test"})).unwrap();
    assert_eq!(result.status, 0);
    assert_eq!(result.body, json!({"from": "C"}));
}
