#![cfg(not(target_arch = "wasm32"))]

use rune_runtime::native::artifact::{verify, ArtifactPin};
use sha2::{Digest, Sha256};
use std::io::{self, Read};

fn pin(bytes: &[u8], max_bytes: usize) -> ArtifactPin {
    ArtifactPin {
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        sha256: format!("{:x}", Sha256::digest(bytes)),
        max_bytes,
    }
}

#[test]
fn verifies_exact_snapshot_and_detects_changes() {
    let mut original = b"example artifact".to_vec();
    let pin = pin(&original, original.len());
    let snapshot = verify(original.as_slice(), &pin).unwrap();
    original[0] = b'X';
    assert_eq!(snapshot.bytes(), b"example artifact");
    assert!(verify(original.as_slice(), &pin).is_err());
}

#[test]
fn checks_standard_sha256_and_multichunk_limit() {
    let settings = ArtifactPin {
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
        max_bytes: 3,
    };
    assert_eq!(verify(&b"abc"[..], &settings).unwrap().bytes(), b"abc");
    let bytes = vec![b'x'; 65_537];
    let mut settings = pin(&bytes, bytes.len());
    assert_eq!(verify(bytes.as_slice(), &settings).unwrap().bytes(), bytes);
    settings.max_bytes -= 1;
    let error = match verify(bytes.as_slice(), &settings) {
        Ok(_) => panic!("expected size failure"),
        Err(error) => error,
    };
    assert!(error.to_string().contains("exceeds"));
}

#[test]
fn rejects_invalid_pins_platform_and_sizes() {
    let bytes = b"1234";
    let mut settings = pin(bytes, bytes.len());
    settings.sha256.make_ascii_uppercase();
    assert_eq!(verify(bytes.as_slice(), &settings).unwrap().bytes(), bytes);
    settings.os.push('x');
    assert!(verify(bytes.as_slice(), &settings).is_err());
    settings.os = std::env::consts::OS.into();
    settings.arch.push('x');
    assert!(verify(bytes.as_slice(), &settings).is_err());
    settings.arch = std::env::consts::ARCH.into();
    settings.sha256 = "abc".into();
    assert!(verify(bytes.as_slice(), &settings).is_err());
    settings = pin(bytes, bytes.len() - 1);
    assert!(verify(bytes.as_slice(), &settings).is_err());
    settings.max_bytes = 0;
    assert!(verify(bytes.as_slice(), &settings).is_err());
    settings.max_bytes = 128 * 1024 * 1024 + 1;
    assert!(verify(bytes.as_slice(), &settings).is_err());
    assert!(verify(&b""[..], &pin(b"", 1)).is_err());
}

struct BrokenReader;
impl Read for BrokenReader {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::other("input failed"))
    }
}

#[test]
fn reports_reader_errors() {
    let error = match verify(BrokenReader, &pin(b"data", 4)) {
        Ok(_) => panic!("expected read failure"),
        Err(error) => error,
    };
    assert!(format!("{error:#}").contains("input failed"));
}
