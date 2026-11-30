//! Experimental inert verification of native artifact bytes.

use anyhow::{bail, ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::io::Read;

const MAX_ARTIFACT_BYTES: usize = 128 * 1024 * 1024;

/// Consumer-supplied artifact pin. These values must not be trusted merely
/// because a package supplied them.
pub struct ArtifactPin {
    pub os: String,
    pub arch: String,
    pub sha256: String,
    pub max_bytes: usize,
}

/// Verified bytes, not a loadable or authorized library handle.
pub struct ArtifactSnapshot {
    bytes: Vec<u8>,
}

impl ArtifactSnapshot {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// Read and verify an exact byte snapshot without executing or loading it.
///
/// The returned bytes do not establish provenance or authorize code execution.
/// A separate path opened later may have changed; the dynamic loader can also
/// load other libraries not covered by this digest.
pub fn verify(mut input: impl Read, pin: &ArtifactPin) -> Result<ArtifactSnapshot> {
    ensure!(
        pin.os == std::env::consts::OS && pin.arch == std::env::consts::ARCH,
        "native artifact does not match the current OS and architecture"
    );
    ensure!(
        pin.sha256.len() == 64 && pin.sha256.bytes().all(|c| c.is_ascii_hexdigit()),
        "native artifact SHA-256 must contain exactly 64 hexadecimal characters"
    );
    ensure!(
        (1..=MAX_ARTIFACT_BYTES).contains(&pin.max_bytes),
        "native artifact size limit must be between 1 and {MAX_ARTIFACT_BYTES} bytes"
    );

    let mut bytes = Vec::new();
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 65536];
    loop {
        let count = input
            .read(&mut buffer)
            .context("cannot read native artifact")?;
        if count == 0 {
            break;
        }
        if count > pin.max_bytes - bytes.len() {
            bail!("native artifact exceeds its size limit");
        }
        bytes.extend_from_slice(&buffer[..count]);
        digest.update(&buffer[..count]);
    }
    ensure!(!bytes.is_empty(), "native artifact is empty");
    ensure!(
        format!("{:x}", digest.finalize()).eq_ignore_ascii_case(&pin.sha256),
        "native artifact SHA-256 does not match the consumer pin"
    );
    Ok(ArtifactSnapshot { bytes })
}
