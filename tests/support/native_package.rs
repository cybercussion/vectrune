use std::{fs, path::Path, process::Command};

pub const KAFKA: &str = r#"
[native]
owner = "kafka"
actions = ["kafka.publish"]

[native.sections]
Kafka = "producer"
"#;

pub fn install(project: &Path, alias: &str, manifest: &str) -> tempfile::TempDir {
    install_with_files(project, alias, manifest, &[])
}

pub fn install_with_files(
    project: &Path,
    alias: &str,
    manifest: &str,
    files: &[(&str, &str)],
) -> tempfile::TempDir {
    let repo = tempfile::tempdir().unwrap();
    fs::write(repo.path().join("vectrune.toml"), manifest).unwrap();
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .current_dir(repo.path())
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "-q"]);
    for (path, source) in files {
        fs::write(repo.path().join(path), source).unwrap();
    }
    git(&["add", "."]);
    git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-qm",
        "fixture",
    ]);
    git(&["tag", "v1"]);
    let path = repo.path().to_string_lossy().replace('\\', "/");
    let mut encoded = String::new();
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"/:._-~".contains(&byte) {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    let path = encoded;
    let url = if path.starts_with('/') {
        format!("file://{path}")
    } else {
        format!("file:///{path}")
    };
    rune_runtime::packages::add(
        project,
        alias,
        rune_runtime::packages::Dependency {
            git: url,
            tag: Some("v1".into()),
            rev: None,
            signer: None,
        },
    )
    .unwrap();
    rune_runtime::packages::install(project, true, false).unwrap();
    repo
}
