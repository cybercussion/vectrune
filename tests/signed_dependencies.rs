use assert_cmd::Command;
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command as Process, Stdio},
};
use tempfile::TempDir;

fn run(command: &mut Process) -> String {
    let output = command.output().expect("execute command");
    assert!(
        output.status.success(),
        "{command:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn git(repo: &Path, home: &Path, args: &[&str]) -> String {
    run(Process::new("git")
        .arg("-C")
        .arg(repo)
        .env("GNUPGHOME", home)
        .args(args))
}

fn gpg(home: &Path, args: &[&str]) -> String {
    run(Process::new("gpg")
        .env("GNUPGHOME", home)
        .args(["--batch", "--pinentry-mode", "loopback", "--passphrase", ""])
        .args(args))
}

fn cli(project: &Path, home: &Path) -> Command {
    let mut command = assert_cmd::cargo::cargo_bin_cmd!("vectrune");
    command.current_dir(project).env("GNUPGHOME", home);
    command
}

fn fingerprint(home: &Path, identity: &str) -> String {
    let output = gpg(home, &["--with-colons", "--list-keys", identity]);
    output
        .lines()
        .find_map(|line| {
            let fields: Vec<_> = line.split(':').collect();
            (fields.first() == Some(&"fpr")).then(|| fields[9].to_string())
        })
        .unwrap()
}

#[test]
fn signed_tags_and_commits_require_the_configured_primary_key() {
    if Process::new("gpg").arg("--version").output().is_err() {
        eprintln!("Skipping OpenPGP integration test: gpg is not installed");
        return;
    }
    let home = TempDir::new().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(home.path(), fs::Permissions::from_mode(0o700)).unwrap();
    }
    let missing_home = TempDir::new().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(missing_home.path(), fs::Permissions::from_mode(0o700)).unwrap();
    }
    gpg(
        home.path(),
        &[
            "--quick-generate-key",
            "Author One <one@example.invalid>",
            "ed25519",
            "cert",
            "0",
        ],
    );
    let signer = fingerprint(home.path(), "one@example.invalid");
    gpg(
        home.path(),
        &["--quick-add-key", &signer, "ed25519", "sign", "0"],
    );
    gpg(
        home.path(),
        &[
            "--quick-generate-key",
            "Author Two <two@example.invalid>",
            "ed25519",
            "sign",
            "0",
        ],
    );
    let wrong = fingerprint(home.path(), "two@example.invalid");
    let repository = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();
    git(repository.path(), home.path(), &["init", "-q"]);
    git(
        repository.path(),
        home.path(),
        &["config", "user.name", "Author One"],
    );
    git(
        repository.path(),
        home.path(),
        &["config", "user.email", "one@example.invalid"],
    );
    git(
        repository.path(),
        home.path(),
        &["config", "user.signingkey", &signer],
    );
    git(
        repository.path(),
        home.path(),
        &["config", "gpg.format", "openpgp"],
    );
    fs::write(
        repository.path().join("shared.rune"),
        "@Config/shared\nvalue = signed\n",
    )
    .unwrap();
    git(repository.path(), home.path(), &["add", "shared.rune"]);
    git(
        repository.path(),
        home.path(),
        &["commit", "-S", "-qm", "signed"],
    );
    let commit = git(repository.path(), home.path(), &["rev-parse", "HEAD"])
        .trim()
        .to_string();
    git(
        repository.path(),
        home.path(),
        &["tag", "-s", "v1", "-m", "signed release"],
    );
    let tag_object = git(
        repository.path(),
        home.path(),
        &["rev-parse", "refs/tags/v1"],
    );
    git(
        repository.path(),
        home.path(),
        &["update-ref", "refs/tags/alias", tag_object.trim()],
    );
    let path = repository.path().to_str().unwrap().replace('\\', "/");
    let url = if path.starts_with('/') {
        format!("file://{path}")
    } else {
        format!("file:///{path}")
    };
    cli(project.path(), home.path())
        .args([
            "deps", "add", &url, "--name", "shared", "--tag", "v1", "--signer", &signer,
        ])
        .assert()
        .success();
    cli(project.path(), home.path())
        .args(["deps", "install"])
        .assert()
        .success();
    cli(project.path(), home.path())
        .args(["deps", "install", "--locked"])
        .assert()
        .success();
    cli(project.path(), home.path())
        .args(["deps", "install", "--locked", "--require-signed"])
        .assert()
        .success();
    cli(project.path(), home.path())
        .args(["deps", "update", "--require-signed"])
        .assert()
        .success();
    let info = cli(project.path(), home.path())
        .args(["deps", "info", "shared"])
        .assert()
        .success();
    let info: serde_json::Value = serde_json::from_slice(&info.get_output().stdout).unwrap();
    assert_eq!(info["signer"], signer);

    let alias_project = TempDir::new().unwrap();
    cli(alias_project.path(), home.path())
        .args([
            "deps", "add", &url, "--name", "shared", "--tag", "alias", "--signer", &signer,
        ])
        .assert()
        .success();
    let alias = cli(alias_project.path(), home.path())
        .args(["deps", "install"])
        .assert()
        .failure();
    assert!(
        String::from_utf8_lossy(&alias.get_output().stderr).contains("must identify that tag name")
    );

    let outer = TempDir::new().unwrap();
    let consumer = TempDir::new().unwrap();
    git(outer.path(), home.path(), &["init", "-q"]);
    git(
        outer.path(),
        home.path(),
        &["config", "user.name", "Author"],
    );
    git(
        outer.path(),
        home.path(),
        &["config", "user.email", "author@example.invalid"],
    );
    fs::write(
        outer.path().join("vectrune.toml"),
        format!("[dependencies.shared]\ngit = \"{url}\"\ntag = \"v1\"\nsigner = \"{signer}\"\n"),
    )
    .unwrap();
    git(outer.path(), home.path(), &["add", "vectrune.toml"]);
    git(outer.path(), home.path(), &["commit", "-qm", "outer"]);
    git(outer.path(), home.path(), &["tag", "v1"]);
    let outer_path = outer.path().to_str().unwrap().replace('\\', "/");
    let outer_url = if outer_path.starts_with('/') {
        format!("file://{outer_path}")
    } else {
        format!("file:///{outer_path}")
    };
    cli(consumer.path(), home.path())
        .args(["deps", "add", &outer_url, "--name", "outer", "--tag", "v1"])
        .assert()
        .success();
    cli(consumer.path(), home.path())
        .args(["deps", "install"])
        .assert()
        .success();
    let failure = cli(consumer.path(), home.path())
        .args(["deps", "install", "--locked", "--require-signed"])
        .assert()
        .failure();
    assert!(String::from_utf8_lossy(&failure.get_output().stderr)
        .contains("Dependency `outer` must declare a signer"));

    git(
        outer.path(),
        home.path(),
        &["config", "user.signingkey", &signer],
    );
    git(
        outer.path(),
        home.path(),
        &["tag", "-s", "signed", "-m", "signed outer"],
    );
    let signed_consumer = TempDir::new().unwrap();
    cli(signed_consumer.path(), home.path())
        .args([
            "deps", "add", &outer_url, "--name", "outer", "--tag", "signed", "--signer", &signer,
        ])
        .assert()
        .success();
    cli(signed_consumer.path(), home.path())
        .args(["deps", "install", "--require-signed"])
        .assert()
        .success();
    cli(signed_consumer.path(), home.path())
        .args(["deps", "install", "--locked", "--require-signed"])
        .assert()
        .success();
    cli(signed_consumer.path(), home.path())
        .args(["deps", "update", "--require-signed"])
        .assert()
        .success();
    let lower_signer = signer.to_ascii_lowercase();
    cli(signed_consumer.path(), home.path())
        .args([
            "deps",
            "install",
            "--locked",
            "--trusted-signer",
            &lower_signer,
        ])
        .assert()
        .success();
    cli(signed_consumer.path(), home.path())
        .args([
            "deps",
            "update",
            "--trusted-signer",
            &wrong,
            "--trusted-signer",
            &signer,
        ])
        .assert()
        .success();
    let failure = cli(signed_consumer.path(), home.path())
        .args(["deps", "install", "--locked", "--trusted-signer", &wrong])
        .assert()
        .failure();
    assert!(String::from_utf8_lossy(&failure.get_output().stderr)
        .contains("Dependency `outer` declares a signer outside the consumer allowlist"));

    git(
        outer.path(),
        home.path(),
        &["config", "user.signingkey", &wrong],
    );
    git(
        outer.path(),
        home.path(),
        &["tag", "-s", "other-key", "-m", "signed by second key"],
    );
    git(
        outer.path(),
        home.path(),
        &["config", "user.signingkey", &signer],
    );
    let distinct_consumer = TempDir::new().unwrap();
    cli(distinct_consumer.path(), home.path())
        .args([
            "deps",
            "add",
            &outer_url,
            "--name",
            "outer",
            "--tag",
            "other-key",
            "--signer",
            &wrong,
        ])
        .assert()
        .success();
    let failure = cli(distinct_consumer.path(), home.path())
        .args(["deps", "install", "--trusted-signer", &wrong])
        .assert()
        .failure();
    assert!(String::from_utf8_lossy(&failure.get_output().stderr)
        .contains("Dependency `outer/shared` declares a signer outside the consumer allowlist"));
    assert!(!distinct_consumer.path().join("vectrune.lock").exists());
    cli(distinct_consumer.path(), home.path())
        .args([
            "deps",
            "install",
            "--trusted-signer",
            &wrong,
            "--trusted-signer",
            &lower_signer,
        ])
        .assert()
        .success();
    let lock = fs::read(distinct_consumer.path().join("vectrune.lock")).unwrap();
    let failure = cli(distinct_consumer.path(), home.path())
        .args(["deps", "install", "--locked", "--trusted-signer", &wrong])
        .assert()
        .failure();
    assert!(String::from_utf8_lossy(&failure.get_output().stderr)
        .contains("Dependency `outer/shared` declares a signer outside the consumer allowlist"));
    assert_eq!(
        fs::read(distinct_consumer.path().join("vectrune.lock")).unwrap(),
        lock
    );

    fs::write(
        outer.path().join("vectrune.toml"),
        format!("[dependencies.shared]\ngit = \"{url}\"\ntag = \"v1\"\n"),
    )
    .unwrap();
    git(outer.path(), home.path(), &["add", "vectrune.toml"]);
    git(
        outer.path(),
        home.path(),
        &["commit", "-qm", "unsigned child"],
    );
    git(
        outer.path(),
        home.path(),
        &["tag", "-s", "unsigned-child", "-m", "unsigned child"],
    );
    let unsigned_child_consumer = TempDir::new().unwrap();
    cli(unsigned_child_consumer.path(), home.path())
        .args([
            "deps",
            "add",
            &outer_url,
            "--name",
            "outer",
            "--tag",
            "unsigned-child",
            "--signer",
            &signer,
        ])
        .assert()
        .success();
    let failure = cli(unsigned_child_consumer.path(), home.path())
        .args(["deps", "install", "--require-signed"])
        .assert()
        .failure();
    assert!(String::from_utf8_lossy(&failure.get_output().stderr)
        .contains("Dependency `outer/shared` must declare a signer"));
    assert!(!unsigned_child_consumer
        .path()
        .join("vectrune.lock")
        .exists());
    let failure = cli(unsigned_child_consumer.path(), home.path())
        .args(["deps", "install", "--trusted-signer", &signer])
        .assert()
        .failure();
    assert!(String::from_utf8_lossy(&failure.get_output().stderr)
        .contains("Dependency `outer/shared` must declare a signer"));
    cli(unsigned_child_consumer.path(), home.path())
        .args(["deps", "install"])
        .assert()
        .success();
    let saved_lock = fs::read(unsigned_child_consumer.path().join("vectrune.lock")).unwrap();
    for operation in ["install", "update"] {
        let failure = cli(unsigned_child_consumer.path(), home.path())
            .args(["deps", operation, "--require-signed"])
            .assert()
            .failure();
        assert!(String::from_utf8_lossy(&failure.get_output().stderr)
            .contains("Dependency `outer/shared` must declare a signer"));
        assert_eq!(
            fs::read(unsigned_child_consumer.path().join("vectrune.lock")).unwrap(),
            saved_lock
        );
    }
    let transitive_info = cli(consumer.path(), home.path())
        .args(["deps", "info", "outer/shared"])
        .assert()
        .success();
    let transitive_info: serde_json::Value =
        serde_json::from_slice(&transitive_info.get_output().stdout).unwrap();
    assert_eq!(transitive_info["signer"], signer);

    let signed_tag = git(
        repository.path(),
        home.path(),
        &["cat-file", "tag", "refs/tags/v1"],
    );
    let mut hash = Process::new("git")
        .arg("-C")
        .arg(repository.path())
        .args(["hash-object", "-t", "tag", "-w", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    hash.stdin
        .take()
        .unwrap()
        .write_all(
            signed_tag
                .replace("signed release", "altered release")
                .as_bytes(),
        )
        .unwrap();
    let output = hash.wait_with_output().unwrap();
    assert!(output.status.success());
    let altered_id = String::from_utf8(output.stdout).unwrap();
    git(
        repository.path(),
        home.path(),
        &["update-ref", "refs/tags/v1", altered_id.trim()],
    );
    let tampered = cli(project.path(), home.path())
        .args(["deps", "install", "--locked", "--trusted-signer", &signer])
        .assert()
        .failure();
    assert!(String::from_utf8_lossy(&tampered.get_output().stderr)
        .contains("signature verification failed"));
    git(
        repository.path(),
        home.path(),
        &["update-ref", "refs/tags/v1", tag_object.trim()],
    );

    let missing = cli(project.path(), missing_home.path())
        .args(["deps", "install", "--locked", "--trusted-signer", &signer])
        .assert()
        .failure();
    assert!(String::from_utf8_lossy(&missing.get_output().stderr)
        .contains("signature verification failed"));
    let manifest = fs::read_to_string(project.path().join("vectrune.toml")).unwrap();
    fs::write(
        project.path().join("vectrune.toml"),
        manifest.replace(&signer, &wrong),
    )
    .unwrap();
    let mismatch = cli(project.path(), home.path())
        .args(["deps", "update"])
        .assert()
        .failure();
    assert!(
        String::from_utf8_lossy(&mismatch.get_output().stderr).contains("signer does not match")
    );
    fs::write(project.path().join("vectrune.toml"), &manifest).unwrap();
    git(repository.path(), home.path(), &["tag", "-f", "v1"]);
    let unsigned = cli(project.path(), home.path())
        .args(["deps", "install", "--locked"])
        .assert()
        .failure();
    assert!(String::from_utf8_lossy(&unsigned.get_output().stderr)
        .contains("signature verification failed"));
    let transitive = cli(consumer.path(), home.path())
        .args(["deps", "install", "--locked"])
        .assert()
        .failure();
    assert!(String::from_utf8_lossy(&transitive.get_output().stderr)
        .contains("signature verification failed"));
    let cached_info = cli(consumer.path(), home.path())
        .args(["deps", "info", "outer/shared"])
        .assert()
        .success();
    let cached_info: serde_json::Value =
        serde_json::from_slice(&cached_info.get_output().stdout).unwrap();
    assert_eq!(cached_info["signer"], signer);

    fs::write(
        repository.path().join("shared.rune"),
        "@Config/shared\nvalue = moved\n",
    )
    .unwrap();
    git(repository.path(), home.path(), &["add", "shared.rune"]);
    git(
        repository.path(),
        home.path(),
        &["commit", "-S", "-qm", "moved"],
    );
    git(
        repository.path(),
        home.path(),
        &["tag", "-f", "-s", "v1", "-m", "moved"],
    );
    let moved = cli(project.path(), home.path())
        .args(["deps", "install", "--locked"])
        .assert()
        .failure();
    assert!(String::from_utf8_lossy(&moved.get_output().stderr)
        .contains("no longer resolves to the locked commit"));

    let project_revision = TempDir::new().unwrap();
    cli(project_revision.path(), home.path())
        .args([
            "deps", "add", &url, "--name", "shared", "--rev", &commit, "--signer", &signer,
        ])
        .assert()
        .success();
    cli(project_revision.path(), home.path())
        .args(["deps", "install"])
        .assert()
        .success();

    fs::write(
        repository.path().join("shared.rune"),
        "@Config/shared\nvalue = unsigned\n",
    )
    .unwrap();
    git(repository.path(), home.path(), &["add", "shared.rune"]);
    git(
        repository.path(),
        home.path(),
        &["commit", "--no-gpg-sign", "-qm", "unsigned"],
    );
    let unsigned_commit = git(repository.path(), home.path(), &["rev-parse", "HEAD"]);
    let unsigned_project = TempDir::new().unwrap();
    cli(unsigned_project.path(), home.path())
        .args([
            "deps",
            "add",
            &url,
            "--name",
            "shared",
            "--rev",
            unsigned_commit.trim(),
            "--signer",
            &signer,
        ])
        .assert()
        .success();
    let result = cli(unsigned_project.path(), home.path())
        .args(["deps", "install"])
        .assert()
        .failure();
    assert!(String::from_utf8_lossy(&result.get_output().stderr)
        .contains("signature verification failed"));

    let revocation_path = home
        .path()
        .join("openpgp-revocs.d")
        .join(format!("{signer}.rev"));
    let revocation = fs::read_to_string(revocation_path).unwrap();
    let revocation_path = home.path().join("revoked.asc");
    fs::write(
        &revocation_path,
        revocation.replace(":-----BEGIN PGP", "-----BEGIN PGP"),
    )
    .unwrap();
    gpg(
        home.path(),
        &["--import", revocation_path.to_str().unwrap()],
    );
    let revoked = cli(project_revision.path(), home.path())
        .args(["deps", "install", "--locked"])
        .assert()
        .failure();
    let error = String::from_utf8_lossy(&revoked.get_output().stderr);
    assert!(
        error.contains("signature verification failed") || error.contains("revoked"),
        "{error}"
    );

    let invalid = TempDir::new().unwrap();
    cli(invalid.path(), home.path())
        .args([
            "deps", "add", &url, "--name", "shared", "--tag", "v1", "--signer", "1234",
        ])
        .assert()
        .failure();
    assert!(!invalid.path().join("vectrune.toml").exists());
    let _ = Process::new("gpgconf")
        .env("GNUPGHOME", home.path())
        .args(["--kill", "gpg-agent"])
        .status();
    let _ = Process::new("gpgconf")
        .env("GNUPGHOME", missing_home.path())
        .args(["--kill", "gpg-agent"])
        .status();
}
