//! Resolve a dependency from an explicitly selected, versioned catalog.
use super::{manifest::validate_name, Dependency};
use anyhow::{bail, ensure, Context, Result};
use reqwest::{redirect::Policy, Url};
use serde::Deserialize;
use std::{collections::HashSet, fs::File, io::Read, time::Duration};

pub(crate) const OFFICIAL: &str = "https://vectrune.com/artifacts/index.json";
const MAX_INDEX: usize = 1024 * 1024;

#[derive(Deserialize)]
struct Index {
    schema_version: u32,
    packages: Vec<Package>,
}

#[derive(Deserialize)]
struct Package {
    id: String,
    git: String,
    default_version: String,
    releases: Vec<Release>,
}

#[derive(Deserialize)]
struct Release {
    version: String,
    commit: String,
}

pub(crate) async fn resolve(
    repository: &str,
    id: &str,
    version: Option<&str>,
    signer: Option<String>,
) -> Result<(Dependency, String)> {
    validate_name(id)?;
    let url = Url::parse(repository).context("Invalid catalog URL")?;
    let local = url.scheme() == "file";
    let bytes = if local {
        let path = url
            .to_file_path()
            .map_err(|_| anyhow::anyhow!("Invalid local catalog path"))?;
        let mut bytes = Vec::new();
        File::open(path)?
            .take((MAX_INDEX + 1) as u64)
            .read_to_end(&mut bytes)?;
        bytes
    } else {
        ensure!(
            url.scheme() == "https" && url.username().is_empty() && url.password().is_none(),
            "Catalog URLs must use HTTPS without credentials, or file:// for a local catalog"
        );
        let mut response = reqwest::Client::builder()
            .redirect(Policy::none())
            .timeout(Duration::from_secs(20))
            .build()?
            .get(url)
            .send()
            .await
            .context("Cannot fetch artifact catalog")?;
        ensure!(
            response.status().is_success(),
            "Artifact catalog returned HTTP {}",
            response.status()
        );
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(
                bytes.len() + chunk.len() <= MAX_INDEX,
                "Artifact catalog exceeds 1 MiB"
            );
            bytes.extend_from_slice(&chunk);
        }
        bytes
    };
    ensure!(bytes.len() <= MAX_INDEX, "Artifact catalog exceeds 1 MiB");
    let index: Index = serde_json::from_slice(&bytes).context("Invalid artifact catalog JSON")?;
    ensure!(
        index.schema_version == 1,
        "Unsupported artifact catalog version {}",
        index.schema_version
    );
    let mut ids = HashSet::new();
    for package in &index.packages {
        validate_name(&package.id)?;
        ensure!(
            ids.insert(&package.id),
            "Duplicate catalog package `{}`",
            package.id
        );
    }
    let package = index
        .packages
        .into_iter()
        .find(|package| package.id == id)
        .with_context(|| format!("Catalog does not list package `{id}`"))?;
    let mut versions = HashSet::new();
    for release in &package.releases {
        semver::Version::parse(&release.version).context("Invalid catalog release version")?;
        ensure!(
            versions.insert(release.version.as_str()),
            "Duplicate release `{}` for `{id}`",
            release.version
        );
    }
    ensure!(
        versions.contains(package.default_version.as_str()),
        "Catalog package `{id}` has no matching default release"
    );
    let selected = version.unwrap_or(&package.default_version);
    let release = package
        .releases
        .iter()
        .find(|release| release.version == selected)
        .with_context(|| format!("Catalog does not list `{id}` version `{selected}`"))?;
    if !local && !package.git.starts_with("https://") {
        bail!("A remote catalog must use HTTPS Git sources");
    }
    let dependency = Dependency {
        git: package.git,
        tag: None,
        rev: Some(release.commit.clone()),
        signer,
    };
    dependency.validate()?;
    Ok((dependency, release.version.clone()))
}
