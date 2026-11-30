#![cfg(all(not(target_arch = "wasm32"), unix))]

#[path = "support/native_package.rs"]
mod native_package;

use serde_json::{json, Value};
use std::{
    fs,
    net::TcpListener,
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};

struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn fixture(dir: &Path) -> std::path::PathBuf {
    fixture_with_options(dir, &["--cfg", "kafka_package"])
}

fn fixture_with_options(dir: &Path, options: &[&str]) -> std::path::PathBuf {
    let path = dir.join(format!(
        "{}fixture{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    ));
    let output = Command::new("rustc")
        .args(["--crate-type", "cdylib", "--edition", "2021"])
        .args(options)
        .arg("tests/fixtures/native_extension.rs")
        .arg("-o")
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    path
}

#[test]
fn approved_library_without_execution_protocol_fails_startup() {
    let temp = tempfile::tempdir().unwrap();
    let library = fixture_with_options(temp.path(), &["--cfg", "no_execution_protocol"]);
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let _package = native_package::install(project.path(), "kafka", native_package::KAFKA);
    let (_, hash) = rune_runtime::native::approval::inspect(&library).unwrap();
    rune_runtime::native::approval::approve(home.path(), project.path(), "kafka", &library, &hash)
        .unwrap();
    let file = project.path().join("app.rune");
    fs::write(&file, "import \"pkg:kafka\"\n@App\ntype = REST\nport = 0\n@Kafka/orders\nsecurity = plaintext\nbootstrap_servers = \"127.0.0.1:9092\"\ndelivery_timeout_ms = 10000\n").unwrap();
    let output = Command::new(assert_cmd::cargo::cargo_bin!("vectrune"))
        .arg(&file)
        .env("HOME", home.path())
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("native package manifest or execution protocol"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[tokio::test]
async fn approved_cli_routes_publish_and_receiver_queue_drains_on_shutdown() {
    let temp = tempfile::tempdir().unwrap();
    let library = fixture(temp.path());
    run_scenario(&library, "127.0.0.1:9092", "events", true).await;
}

#[tokio::test]
#[ignore = "loads a trusted test extension and writes to an isolated plaintext broker"]
async fn approved_cli_publishes_to_real_kafka() {
    let library =
        std::env::var("VECTRUNE_KAFKA_TEST_LIBRARY").expect("trusted test library required");
    let bootstrap =
        std::env::var("VECTRUNE_KAFKA_TEST_BOOTSTRAP").expect("isolated bootstrap required");
    let topic = std::env::var("VECTRUNE_KAFKA_TEST_TOPIC").expect("isolated topic required");
    assert!(Path::new(&library).is_absolute());
    run_scenario(Path::new(&library), &bootstrap, &topic, false).await;
}

async fn run_scenario(library: &Path, bootstrap: &str, topic: &str, fixture: bool) {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let kafka_manifest = if fixture {
        native_package::KAFKA
    } else {
        r#"
[native]
owner = "kafka"
actions = ["kafka.publish"]
sources = ["KafkaConsumer"]
[native.sections]
Kafka = "producer"
KafkaConsumer = "consumer"
"#
    };
    let _package = native_package::install(project.path(), "kafka", kafka_manifest);
    let (_, hash) = rune_runtime::native::approval::inspect(library).unwrap();
    rune_runtime::native::approval::approve(home.path(), project.path(), "kafka", library, &hash)
        .unwrap();
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let file = project.path().join("app.rune");
    let mut source = include_str!("../examples/api/kafka_orders.rune")
        .replace("type = REST", &format!("type = REST\nport = {port}"))
        .replace(
            "\"127.0.0.1:9092\"",
            &serde_json::to_string(bootstrap).unwrap(),
        )
        .replace(
            "topic: \"orders\"",
            &format!("topic: {}", serde_json::to_string(topic).unwrap()),
        );
    let sample_dir = tempfile::tempdir().unwrap();
    if fixture {
        let _sender_package = native_package::install(
            project.path(),
            "sender",
            r#"
[native]
owner = "sample"
actions = ["sample.publish"]
[native.sections]
Sender = "settings"
"#,
        );
        let sample = fixture_with_options(sample_dir.path(), &["--cfg", "sample_package"]);
        let (_, hash) = rune_runtime::native::approval::inspect(&sample).unwrap();
        let output = Command::new(assert_cmd::cargo::cargo_bin!("vectrune"))
            .env("HOME", home.path())
            .args(["native", "approve"])
            .arg(&sample)
            .args(["--sha256", &hash, "--package", "sample", "--project"])
            .arg(project.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        source.insert_str(0, "import \"pkg:sender\"\n");
        source.push_str(
            r#"

@Sender/secondary
enabled = true

@Route/POST /sample
run:
    event = { message: "hello" }
    receipt = sample.publish secondary event
    respond 200 receipt
"#,
        );
    }
    fs::write(&file, source).unwrap();
    let log = project.path().join("server.log");
    let log_file = fs::File::create(&log).unwrap();
    let mut child = Running(
        Command::new(assert_cmd::cargo::cargo_bin!("vectrune"))
            .arg(&file)
            .env("HOME", home.path())
            .stdout(Stdio::from(log_file.try_clone().unwrap()))
            .stderr(Stdio::from(log_file))
            .spawn()
            .unwrap(),
    );
    let client = reqwest::Client::new();
    let base = format!("http://127.0.0.1:{port}");
    let input = json!({
        "id": 42,
        "name": "Test order",
        "email": "test@example.invalid",
        "skus": [{"id": 1, "price": 2, "amount": 3}]
    });
    let mut response = None;
    for _ in 0..150 {
        if let Ok(result) = client
            .post(format!("{base}/orders"))
            .json(&input)
            .send()
            .await
        {
            response = Some(result);
            break;
        }
        assert!(
            child.0.try_wait().unwrap().is_none(),
            "server stopped: {}",
            fs::read_to_string(&log).unwrap()
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    let response = response.expect("server did not start");
    let status = response.status();
    let body = response.text().await.unwrap();
    assert_eq!(status, 201, "{body}");
    let receipt = serde_json::from_str::<Value>(&body).unwrap();
    assert_eq!(receipt["partition"], 0);
    assert!(receipt["offset"].as_i64().unwrap() >= 0);
    if fixture {
        assert_eq!(receipt["offset"], 42);
    }
    let queued = client
        .post(format!("{base}/ordersAsync"))
        .json(&input)
        .send()
        .await
        .unwrap();
    assert_eq!(queued.status(), 202);
    let queued: Value = queued.json().await.unwrap();
    assert_eq!(queued["queued"], true);
    let id = queued["queueId"].as_str().unwrap();
    let invalid = client
        .post(format!("{base}/orders"))
        .json(&json!({"id": 42, "name": "Invalid"}))
        .send()
        .await
        .unwrap();
    assert_eq!(invalid.status(), 400);
    if fixture {
        let result = client.post(format!("{base}/sample")).send().await.unwrap();
        assert_eq!(result.status(), 200);
        assert_eq!(
            result.json::<Value>().await.unwrap(),
            json!({"accepted": true})
        );
    }
    let mut acknowledged = false;
    for _ in 0..100 {
        let status: Value = client
            .get(format!("{base}/ordersAsync/status/{id}"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if status["status"] == "acknowledged" {
            assert!(status["receipt"]["offset"].as_i64().unwrap() >= 0);
            if fixture {
                assert_eq!(status["receipt"]["offset"], 42);
            }
            acknowledged = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(acknowledged, "queue did not acknowledge");
    assert!(Command::new("kill")
        .args(["-INT", &child.0.id().to_string()])
        .status()
        .unwrap()
        .success());
    for _ in 0..100 {
        if let Some(status) = child.0.try_wait().unwrap() {
            assert!(
                status.success(),
                "server failed: {}",
                fs::read_to_string(&log).unwrap()
            );
            return;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    panic!("shutdown did not complete");
}

#[test]
fn native_source_runs_the_receiver_and_stops_on_unacknowledged_work() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let library = fixture_with_options(temp.path(), &["--cfg", "source_package"]);
    let _package = native_package::install(
        project.path(),
        "stream",
        r#"
[native]
owner = "sample"
actions = []
sources = ["SampleStream"]
[native.sections]
SampleStream = "settings"
"#,
    );
    let (_, hash) = rune_runtime::native::approval::inspect(&library).unwrap();
    rune_runtime::native::approval::approve(home.path(), project.path(), "sample", &library, &hash)
        .unwrap();
    let file = project.path().join("app.rune");
    fs::write(
        &file,
        r#"
import "pkg:stream"

@App
type = REST
port = 0

@SampleStream/orders
receiver = handle

@BackgroundJob/handle
mode = receiver
onreceive(record):
    log "received {record.payload}"
    if record.payload == "second":
        respond 422 "rejected"
"#,
    )
    .unwrap();
    let log = project.path().join("server.log");
    let log_file = fs::File::create(&log).unwrap();
    let mut child = Running(
        Command::new(assert_cmd::cargo::cargo_bin!("vectrune"))
            .arg(&file)
            .env("HOME", home.path())
            .stdout(Stdio::from(log_file.try_clone().unwrap()))
            .stderr(Stdio::from(log_file))
            .spawn()
            .unwrap(),
    );
    let status = (0..200)
        .find_map(|_| {
            let status = child.0.try_wait().unwrap();
            if status.is_none() {
                std::thread::sleep(Duration::from_millis(25));
            }
            status
        })
        .expect("service did not stop after a failed handler");
    let log = fs::read_to_string(log).unwrap();
    assert!(!status.success(), "{log}");
    assert!(
        log.contains("received first") && log.contains("received second"),
        "{log}"
    );
    assert!(
        log.contains("native source handler did not acknowledge"),
        "{log}"
    );
}
