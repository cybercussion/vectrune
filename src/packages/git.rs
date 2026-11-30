use super::Dependency;
use anyhow::{bail, Context, Result};
use std::fs;
use std::path::{Component, Path};
use std::process::{Command, Stdio};

fn git() -> Command {
    let mut command = Command::new("git");
    command.args([
        "-c",
        "protocol.ext.allow=never",
        "-c",
        "core.hooksPath=",
        // Archive bytes and their lockfile digest must agree across hosts.
        "-c",
        "core.autocrlf=false",
        "-c",
        "core.eol=lf",
    ]);
    command.env("GIT_TERMINAL_PROMPT", "0");
    command
}

fn run(command: &mut Command, description: &str) -> Result<()> {
    let status = command
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .with_context(|| format!("Cannot run Git to {description}"))?;
    if !status.success() {
        bail!("Git could not {description} ({status}); check the source and Git credentials");
    }
    Ok(())
}

fn verify_signature(repo: &Path, source: &Dependency, commit: &str) -> Result<()> {
    let Some(expected) = &source.signer else {
        return Ok(());
    };
    let (command, object) = match &source.tag {
        Some(tag) => ("verify-tag", format!("refs/tags/{tag}")),
        None => ("verify-commit", commit.to_string()),
    };
    let output = git()
        .args(["-c", "gpg.format=openpgp", "-c", "gpg.program=gpg"])
        .arg("--git-dir")
        .arg(repo)
        .args([command, "--raw", "--"])
        .arg(&object)
        .output()
        .context("Cannot run Git for OpenPGP signature verification")?;
    if !output.status.success() {
        bail!("OpenPGP signature verification failed for {object}; check the signature and local GnuPG public keyring");
    }
    check_openpgp_status(&output.stderr, expected)?;
    if let Some(tag) = &source.tag {
        let output = git()
            .arg("--git-dir")
            .arg(repo)
            .args(["cat-file", "tag", &object])
            .output()
            .context("Cannot inspect signed Git tag")?;
        if !output.status.success() {
            bail!("Cannot inspect signed Git tag `{tag}`");
        }
        let headers: Vec<_> = output
            .stdout
            .split(|byte| *byte == b'\n')
            .take_while(|line| !line.is_empty())
            .collect();
        let field = |prefix: &[u8]| -> Option<&[u8]> {
            let mut values = headers.iter().filter_map(|line| line.strip_prefix(prefix));
            let value = values.next()?;
            if values.next().is_some() {
                return None;
            }
            Some(value)
        };
        if field(b"tag ") != Some(tag.as_bytes())
            || field(b"type ") != Some(b"commit".as_slice())
            || field(b"object ") != Some(commit.as_bytes())
        {
            bail!("Signed tag `{tag}` must identify that tag name and point directly to the selected commit");
        }
    }
    Ok(())
}

fn check_openpgp_status(output: &[u8], expected: &str) -> Result<()> {
    let stderr =
        std::str::from_utf8(output).context("Git returned invalid OpenPGP verification status")?;
    let statuses: Vec<_> = stderr
        .lines()
        .filter_map(|line| line.strip_prefix("[GNUPG:] "))
        .collect();
    if statuses.iter().any(|status| {
        let name = status.split_whitespace().next().unwrap_or("");
        matches!(
            name,
            "BADSIG"
                | "ERRSIG"
                | "EXPSIG"
                | "EXPKEYSIG"
                | "REVKEYSIG"
                | "KEYEXPIRED"
                | "SIGEXPIRED"
                | "NO_PUBKEY"
                | "FAILURE"
        )
    }) {
        bail!("OpenPGP signature or signing key is invalid, expired, or revoked");
    }
    let signatures: Vec<_> = statuses
        .iter()
        .filter_map(|line| line.strip_prefix("VALIDSIG "))
        .collect();
    if signatures.len() != 1 {
        bail!("Expected exactly one valid OpenPGP signature");
    }
    let primary = signatures[0]
        .split_whitespace()
        .nth(9)
        .context("GnuPG did not report the primary signing key fingerprint")?;
    if !primary.eq_ignore_ascii_case(expected) {
        bail!("OpenPGP signer does not match the configured primary key fingerprint");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::check_openpgp_status;

    #[test]
    fn status_requires_one_valid_signature_with_matching_primary_key() {
        const PRIMARY: &str = "0123456789ABCDEF0123456789ABCDEF01234567";
        let valid = format!("[GNUPG:] VALIDSIG SUBKEY 2026-01-01 1 0 4 0 22 8 00 {PRIMARY}\n");
        assert!(check_openpgp_status(valid.as_bytes(), &PRIMARY.to_lowercase()).is_ok());
        assert!(check_openpgp_status(valid.as_bytes(), "OTHER").is_err());
        assert!(check_openpgp_status(b"[GNUPG:] GOODSIG x\n", PRIMARY).is_err());
        assert!(check_openpgp_status(format!("{valid}{valid}").as_bytes(), PRIMARY).is_err());
        for invalid in [
            "BADSIG",
            "ERRSIG",
            "EXPSIG",
            "EXPKEYSIG",
            "REVKEYSIG",
            "KEYEXPIRED",
            "SIGEXPIRED",
            "NO_PUBKEY",
            "FAILURE",
        ] {
            let output = format!("{valid}[GNUPG:] {invalid} 1\n");
            assert!(
                check_openpgp_status(output.as_bytes(), PRIMARY).is_err(),
                "{invalid}"
            );
        }
    }
}

pub fn extract(
    source: &Dependency,
    locked_commit: Option<&str>,
    destination: &Path,
) -> Result<String> {
    source.validate()?;
    let temp = tempfile::tempdir()?;
    let repo = temp.path().join("repo.git");
    run(
        git()
            .args(["clone", "--bare", "--no-local", "--"])
            .arg(&source.git)
            .arg(&repo),
        "clone dependency",
    )?;
    let selector = if let Some(commit) = locked_commit {
        commit.to_string()
    } else if let Some(tag) = &source.tag {
        format!("refs/tags/{tag}")
    } else {
        source.rev.clone().context("Missing dependency revision")?
    };
    let output = git()
        .arg("--git-dir")
        .arg(&repo)
        .args(["rev-parse", "--verify", "--end-of-options"])
        .arg(format!("{selector}^{{commit}}"))
        .output()?;
    if !output.status.success() {
        bail!(
            "Git revision could not be resolved: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let commit = String::from_utf8(output.stdout)?.trim().to_string();
    if !(commit.len() == 40 || commit.len() == 64)
        || !commit
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    {
        bail!("Git returned an invalid commit ID");
    }
    if source.signer.is_some() && source.tag.is_some() && locked_commit.is_some() {
        let tag = source.tag.as_ref().unwrap();
        let output = git()
            .arg("--git-dir")
            .arg(&repo)
            .args(["rev-parse", "--verify", "--end-of-options"])
            .arg(format!("refs/tags/{tag}^{{commit}}"))
            .output()?;
        if !output.status.success() || String::from_utf8(output.stdout)?.trim() != commit {
            bail!("Signed tag `{tag}` no longer resolves to the locked commit");
        }
    }
    verify_signature(&repo, source, &commit)?;
    let archive_path = temp.path().join("source.tar");
    let archive = fs::File::create(&archive_path)?;
    let status = git()
        .arg("--git-dir")
        .arg(&repo)
        .args(["archive", "--format=tar", &commit])
        .stdout(Stdio::from(archive))
        .stderr(Stdio::null())
        .status()?;
    if !status.success() {
        bail!("Git could not archive dependency");
    }
    let mut archive = tar::Archive::new(fs::File::open(archive_path)?);
    let mut count = 0u64;
    let mut total = 0u64;
    for entry in archive.entries()? {
        let mut entry = entry?;
        count += 1;
        total = total
            .checked_add(entry.size())
            .context("Package size overflow")?;
        if count > 100_000 || total > 512 * 1024 * 1024 {
            bail!("Package exceeds extraction limits");
        }
        let kind = entry.header().entry_type();
        if kind.is_pax_global_extensions() {
            continue;
        }
        if !kind.is_file() && !kind.is_dir() {
            bail!("Package archives cannot contain symlinks or special files");
        }
        let path = entry.path()?;
        if path
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
        {
            bail!("Package archive contains an unsafe path");
        }
        if !entry.unpack_in(destination)? {
            bail!("Package archive path escapes destination");
        }
    }
    Ok(commit)
}
