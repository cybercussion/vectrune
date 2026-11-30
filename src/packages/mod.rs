//! Git dependencies. Package installation never executes package code.
mod git;
mod manifest;
pub(crate) mod registry;
pub(crate) mod scaffold;

use anyhow::{bail, Context, Result};
pub use manifest::{Dependency, NativePackage};
use manifest::{Lock, LockedPackage, Manifest};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

const MANIFEST: &str = "vectrune.toml";
const LOCKFILE: &str = "vectrune.lock";

pub(crate) fn user_home() -> Option<PathBuf> {
    #[cfg(windows)]
    let key = "USERPROFILE";
    #[cfg(not(windows))]
    let key = "HOME";
    std::env::var_os(key)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

pub(crate) fn global_project(home: &Path, create: bool) -> Result<PathBuf> {
    let base = home.canonicalize()?.join(".vectrune");
    let root = base.join("global");
    for directory in [&base, &root] {
        #[cfg(unix)]
        crate::native::approval::private_dir(directory, create)
            .with_context(|| format!("Cannot use global package directory {}", directory.display()))?;
        #[cfg(not(unix))]
        {
            if create {
                fs::create_dir_all(directory)?;
            }
            if !fs::symlink_metadata(directory)?.is_dir() {
                bail!("Global package path is not a directory: {}", directory.display());
            }
        }
    }
    Ok(root)
}

pub fn project_root(start: &Path) -> Option<PathBuf> {
    let start = start.canonicalize().ok()?;
    let start = if start.is_dir() {
        start.as_path()
    } else {
        start.parent()?
    };
    start
        .ancestors()
        .find(|dir| dir.join(MANIFEST).is_file())
        .map(Path::to_path_buf)
}

fn read_manifest(root: &Path) -> Result<Manifest> {
    let path = root.join(MANIFEST);
    let manifest: Manifest = toml::from_str(
        &fs::read_to_string(&path).with_context(|| format!("Cannot read {}", path.display()))?,
    )
    .with_context(|| format!("Invalid {}", path.display()))?;
    manifest.validate()?;
    if let Some(package) = &manifest.package {
        if let Some(readme) = &package.readme {
            validate_metadata_file(root, readme, false)?;
        }
    }
    for path in manifest.exports.values() {
        validate_metadata_file(root, path, true)?;
    }
    if let Some(tool) = manifest.native.as_ref().and_then(|native| native.tool.as_ref()) {
        validate_metadata_file(root, &tool.entrypoint, true)?;
    }
    Ok(manifest)
}

fn validate_metadata_file(root: &Path, path: &str, rune: bool) -> Result<()> {
    let relative = Path::new(path);
    if path.is_empty()
        || path.contains('\\')
        || path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
        || relative
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        bail!("Metadata path `{path}` must be relative and stay within the package");
    }
    if rune && relative.extension().and_then(|ext| ext.to_str()) != Some("rune") {
        bail!("Export `{path}` must be a .rune file");
    }
    let root = root.canonicalize()?;
    let file = root
        .join(relative)
        .canonicalize()
        .with_context(|| format!("Metadata file `{path}` does not exist"))?;
    if !file.starts_with(&root) || !file.is_file() {
        bail!("Metadata file `{path}` must be a file within the package");
    }
    Ok(())
}

fn read_lock(root: &Path) -> Result<Lock> {
    let path = root.join(LOCKFILE);
    let lock: Lock = toml::from_str(&fs::read_to_string(&path).with_context(|| {
        format!(
            "Cannot read {}; run `vectrune deps install`",
            path.display()
        )
    })?)
    .with_context(|| format!("Invalid {}", path.display()))?;
    lock.validate()?;
    Ok(lock)
}

fn require_matching(manifest: &Manifest, lock: &Lock) -> Result<()> {
    let locked: BTreeMap<_, _> = lock
        .packages
        .iter()
        .filter(|(name, _)| !name.contains('/'))
        .map(|(name, package)| (name.clone(), package.source.clone()))
        .collect();
    if manifest.dependencies != locked {
        bail!("Dependency manifest and lockfile differ; run `vectrune deps update`");
    }
    Ok(())
}

fn cache_path(root: &Path, version: u32, name: &str, digest: &str) -> PathBuf {
    let name = if version == 1 {
        name.to_string()
    } else {
        format!("p-{:x}", Sha256::digest(name.as_bytes()))
    };
    root.join(".vectrune")
        .join("packages")
        .join(format!("{name}-{digest}"))
}

/// Hash normalized relative paths and file bytes, rejecting links and special files.
fn tree_hash(root: &Path) -> Result<String> {
    let mut entries = Vec::new();
    for entry in walkdir::WalkDir::new(root).min_depth(1).follow_links(false) {
        let entry = entry?;
        let kind = entry.file_type();
        if !kind.is_file() && !kind.is_dir() {
            bail!(
                "Package contains a symlink or special file: {}",
                entry.path().display()
            );
        }
        let relative = entry.path().strip_prefix(root)?;
        let path = relative.to_str().context("Package paths must be UTF-8")?;
        if path.contains('\\') && cfg!(not(windows)) {
            bail!("Package paths cannot contain backslashes");
        }
        let path = path.replace('\\', "/");
        entries.push((path, entry.path().to_path_buf(), kind.is_dir()));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hash = Sha256::new();
    for (name, path, is_dir) in entries {
        hash.update(if is_dir { b"D" } else { b"F" });
        hash.update((name.len() as u64).to_be_bytes());
        hash.update(name.as_bytes());
        if !is_dir {
            let mut file = fs::File::open(&path)?;
            hash.update(file.metadata()?.len().to_be_bytes());
            let mut buffer = [0; 65536];
            loop {
                let count = file.read(&mut buffer)?;
                if count == 0 {
                    break;
                }
                hash.update(&buffer[..count]);
            }
        }
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn check_package(
    root: &Path,
    version: u32,
    name: &str,
    package: &LockedPackage,
) -> Result<PathBuf> {
    let path = cache_path(root, version, name, &package.sha256);
    let metadata = fs::symlink_metadata(&path).with_context(|| {
        format!("Package `{name}` is not installed; run `vectrune deps install`")
    })?;
    if !metadata.file_type().is_dir() {
        bail!("Package `{name}` is not installed; run `vectrune deps install`");
    }
    if tree_hash(&path)? != package.sha256 {
        bail!("Package `{name}` failed integrity verification; remove its cache directory and reinstall");
    }
    Ok(path)
}

fn containing_package(base: &Path) -> Option<PathBuf> {
    base.ancestors()
        .find(|dir| {
            dir.parent().is_some_and(|parent| {
                parent.file_name().is_some_and(|name| name == "packages")
                    && parent
                        .parent()
                        .and_then(Path::file_name)
                        .is_some_and(|name| name == ".vectrune")
            })
        })
        .map(Path::to_path_buf)
}

pub fn is_installed_source(path: &Path) -> bool {
    containing_package(path).is_some()
}

pub fn package_owner(path: &Path) -> Option<PathBuf> {
    containing_package(path)
}

pub fn source_display_path(path: &Path) -> Option<String> {
    let package = containing_package(path)?;
    let name = package.file_name()?.to_str()?;
    let relative = path
        .strip_prefix(&package)
        .ok()?
        .to_str()?
        .replace('\\', "/");
    Some(format!("packages/{name}/{relative}"))
}

fn validate_cache(root: &Path) -> Result<()> {
    for path in [
        root.join(".vectrune"),
        root.join(".vectrune").join("packages"),
    ] {
        match fs::symlink_metadata(&path) {
            Ok(metadata) if !metadata.file_type().is_dir() => {
                bail!("Package cache path is not a directory: {}", path.display())
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeImport {
    pub project: PathBuf,
    pub package: PathBuf,
    pub syntax: NativePackage,
}

/// Resolve metadata from an installed, locked package without loading native code.
pub fn resolve_native_import(base: &Path, name: &str) -> Result<NativeImport> {
    let (project, package) = resolve_package(base, name)?;
    let syntax = read_manifest(&package)?
        .native
        .with_context(|| format!("Package `{name}` does not declare native syntax; use `pkg:{name}/path.rune` for Rune sources"))?;
    Ok(NativeImport { project, package, syntax })
}

/// Discover a tool locally, then in the user's global package project.
pub(crate) fn find_tool(base: &Path, alias: &str) -> Result<Option<NativeImport>> {
    if manifest::validate_name(alias).is_err() || base.join(alias).exists() {
        return Ok(None);
    }
    if let Some(project) = project_root(base) {
        if read_manifest(&project)?.dependencies.contains_key(alias) {
            return find_project_tool(&project, alias);
        }
    }
    if let Some(home) = user_home() {
        if home.join(".vectrune/global").join(MANIFEST).is_file() {
            let project = global_project(&home, false)?;
            if read_manifest(&project)?.dependencies.contains_key(alias) {
                return find_project_tool(&project, alias);
            }
        }
    }
    Ok(None)
}

fn find_project_tool(project: &Path, alias: &str) -> Result<Option<NativeImport>> {
    let (project, package) = resolve_package(project, alias)?;
    Ok(read_manifest(&package)?
        .native
        .filter(|syntax| syntax.tool.is_some())
        .map(|syntax| NativeImport { project, package, syntax }))
}

/// Resolve an explicit package source import without fetching or executing code.
pub fn resolve_import(base: &Path, import: &str) -> Result<PathBuf> {
    let (name, subpath) = import
        .split_once('/')
        .context("Package import must be `pkg:name/path.rune`")?;
    let relative = Path::new(subpath);
    if subpath.is_empty()
        || subpath.contains('\\')
        || relative
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        bail!("Package import path must contain only relative path components");
    }
    let (_, package_root) = resolve_package(base, name)?;
    let target = package_root
        .join(relative)
        .canonicalize()
        .with_context(|| format!("Package `{name}` does not contain `{subpath}`"))?;
    if !target.starts_with(&package_root) {
        bail!("Package import escapes its package");
    }
    Ok(target)
}

fn resolve_package(base: &Path, name: &str) -> Result<(PathBuf, PathBuf)> {
    manifest::validate_name(name)?;
    let parent = containing_package(base);
    let root = if let Some(parent) = &parent {
        parent
            .parent()
            .and_then(Path::parent)
            .and_then(Path::parent)
            .context("Invalid package cache path")?
            .to_path_buf()
    } else {
        project_root(base).context("Package import needs a vectrune.toml in a parent directory")?
    };
    validate_cache(&root)?;
    let manifest = read_manifest(&root)?;
    let lock = read_lock(&root)?;
    require_matching(&manifest, &lock)?;
    let key = if let Some(parent) = parent {
        let (parent_key, parent_package) = lock
            .packages
            .iter()
            .find(|(key, entry)| cache_path(&root, lock.version, key, &entry.sha256) == parent)
            .context("Importing package is not present in the lockfile")?;
        check_package(&root, lock.version, parent_key, parent_package)?;
        let package_manifest = read_manifest(&parent)?;
        let declared = package_manifest.dependencies.get(name).with_context(|| {
            format!("Package `{parent_key}` does not declare dependency `{name}`")
        })?;
        let key = format!("{parent_key}/{name}");
        let entry = lock.packages.get(&key).with_context(|| {
            format!("Dependency `{key}` is not locked; run `vectrune deps update`")
        })?;
        if &entry.source != declared {
            bail!("Dependency `{key}` differs from its manifest; run `vectrune deps update`");
        }
        key
    } else {
        name.to_string()
    };
    let package = lock
        .packages
        .get(&key)
        .with_context(|| format!("Unknown package `{key}`"))?;
    let package_root = check_package(&root, lock.version, &key, package)?.canonicalize()?;
    Ok((root, package_root))
}

/// Confine relative imports made by installed packages to their own tree.
pub fn resolve_relative(base: &Path, import: &str) -> Result<PathBuf> {
    let target = base.join(import);
    if let Some(package_root) = containing_package(base) {
        let package_root = package_root.canonicalize()?;
        let resolved = target
            .canonicalize()
            .with_context(|| format!("Cannot resolve import `{import}`"))?;
        if !resolved.starts_with(package_root) {
            bail!("Package import escapes its package");
        }
        return Ok(resolved);
    }
    Ok(target)
}

struct InspectedPackage {
    package: LockedPackage,
    metadata: Option<Manifest>,
    path: PathBuf,
}

fn inspect_package(root: &Path, name: &str) -> Result<InspectedPackage> {
    let segments: Vec<_> = name.split('/').collect();
    if segments.len() > 32 {
        bail!("Dependency path exceeds maximum depth");
    }
    for segment in &segments {
        manifest::validate_name(segment)?;
    }
    let root = root.canonicalize()?;
    validate_cache(&root)?;
    let mut manifest = read_manifest(&root)?;
    let lock = read_lock(&root)?;
    require_matching(&manifest, &lock)?;
    let mut key = String::new();
    let mut selected = None;
    for segment in segments {
        let declared = manifest
            .dependencies
            .get(segment)
            .with_context(|| format!("Dependency `{segment}` is not declared at `{key}`"))?;
        if !key.is_empty() {
            key.push('/');
        }
        key.push_str(segment);
        let package = lock
            .packages
            .get(&key)
            .with_context(|| format!("Unknown package `{key}`"))?;
        if &package.source != declared {
            bail!("Dependency `{key}` differs from its manifest; run `vectrune deps update`");
        }
        let path = check_package(&root, lock.version, &key, package)?;
        let metadata = if path.join(MANIFEST).exists() {
            Some(read_manifest(&path)?)
        } else {
            None
        };
        manifest = metadata.clone().unwrap_or_default();
        selected = Some(InspectedPackage {
            package: package.clone(),
            metadata,
            path,
        });
    }
    Ok(selected.expect("validated nonempty dependency path"))
}

/// Read declared metadata from an installed dependency after checking every
/// package and declaration along its alias path. This does not verify signatures.
pub fn info(root: &Path, name: &str) -> Result<serde_json::Value> {
    let inspected = inspect_package(root, name)?;
    let package = inspected.package;
    Ok(serde_json::json!({
        "alias": name,
        "commit": package.commit,
        "sha256": package.sha256,
        "signer": package.source.signer,
        "manifest": inspected.metadata
    }))
}

/// Inspect an installed package's artifact without loading or authorizing it.
///
/// The consumer supplies the independent binary pin. Cached-tree and artifact
/// checks are not an atomic filesystem snapshot and signatures are not
/// reverified here. Do not use this as a secure path-based loading grant.
#[allow(dead_code)]
pub fn inspect_native_artifact(
    root: &Path,
    name: &str,
    relative: &str,
    pin: &crate::native::artifact::ArtifactPin,
) -> Result<crate::native::artifact::ArtifactSnapshot> {
    let path = Path::new(relative);
    if relative.is_empty()
        || relative.contains('\\')
        || relative
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
        || path
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        bail!("Native artifact path must contain only relative path components");
    }
    let inspected = inspect_package(root, name)?;
    let mut entry = inspected.path.clone();
    for component in path.components() {
        entry.push(component.as_os_str());
        let metadata = fs::symlink_metadata(&entry)
            .with_context(|| format!("Cannot inspect native artifact `{relative}`"))?;
        if metadata.file_type().is_symlink() {
            bail!("Native artifact path cannot contain symlinks");
        }
        if entry == inspected.path.join(path) {
            if !metadata.file_type().is_file() {
                bail!("Native artifact must be a regular file");
            }
        } else if !metadata.file_type().is_dir() {
            bail!("Native artifact parent must be a directory");
        }
    }
    let package_root = inspected.path.canonicalize()?;
    let artifact = package_root
        .join(path)
        .canonicalize()
        .with_context(|| format!("Cannot resolve native artifact `{relative}`"))?;
    if !artifact.starts_with(&package_root) || !artifact.is_file() {
        bail!("Native artifact must be a file within its package");
    }
    let file = fs::File::open(&artifact)
        .with_context(|| format!("Cannot open native artifact `{relative}`"))?;
    crate::native::artifact::verify(file, pin)
}

struct Installer<'a> {
    root: &'a Path,
    cache: PathBuf,
    version: u32,
    previous: Option<&'a Lock>,
    unlocked_root: Option<&'a str>,
    require_signed: bool,
    trusted_signers: &'a BTreeSet<String>,
    packages: BTreeMap<String, LockedPackage>,
    ancestors: Vec<(String, String, String)>,
}

impl Installer<'_> {
    fn resolve(mut self, manifest: &Manifest) -> Result<Lock> {
        for (name, source) in &manifest.dependencies {
            self.install(name, source)?;
        }
        Ok(Lock {
            version: self.version,
            packages: self.packages,
        })
    }

    fn install(&mut self, key: &str, source: &Dependency) -> Result<()> {
        if key.split('/').count() > 32 || self.packages.len() >= 256 {
            bail!("Dependency graph exceeds its depth or package limit at `{key}`");
        }
        if self.require_signed && source.signer.is_none() {
            bail!("Dependency `{key}` must declare a signer under the signature policy");
        }
        if !self.trusted_signers.is_empty() {
            let signer = source
                .signer
                .as_ref()
                .context("Signature policy requires a signer")?;
            if !self.trusted_signers.contains(&signer.to_ascii_uppercase()) {
                bail!("Dependency `{key}` declares a signer outside the consumer allowlist");
            }
        }
        let previous = self
            .previous
            .filter(|_| key.split('/').next() != self.unlocked_root);
        let previous = match previous {
            Some(lock) => {
                let entry = lock.packages.get(key).with_context(|| {
                    format!("Dependency `{key}` is not locked; run `vectrune deps update`")
                })?;
                if &entry.source != source {
                    bail!(
                        "Dependency `{key}` differs from its manifest; run `vectrune deps update`"
                    );
                }
                Some(entry.clone())
            }
            None => None,
        };
        // Signed dependencies are reverified on every install, even when cached.
        let installed = if source.signer.is_some() {
            None
        } else if let Some(entry) = &previous {
            let path = cache_path(self.root, self.version, key, &entry.sha256);
            match fs::symlink_metadata(&path) {
                Ok(_) => Some((
                    entry.clone(),
                    check_package(self.root, self.version, key, entry)?,
                )),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => return Err(error.into()),
            }
        } else {
            None
        };
        let (entry, path) = match installed {
            Some(installed) => installed,
            None => {
                let staged = tempfile::Builder::new()
                    .prefix(".install-")
                    .tempdir_in(&self.cache)?;
                let commit = git::extract(
                    source,
                    previous.as_ref().map(|p| p.commit.as_str()),
                    staged.path(),
                )
                .with_context(|| format!("Cannot install dependency `{key}`"))?;
                let digest = tree_hash(staged.path())?;
                if let Some(expected) = &previous {
                    if expected.commit != commit || expected.sha256 != digest {
                        bail!("Package `{key}` does not match the lockfile");
                    }
                }
                let entry = LockedPackage {
                    source: source.clone(),
                    commit,
                    sha256: digest,
                };
                let target = cache_path(self.root, self.version, key, &entry.sha256);
                match fs::symlink_metadata(&target) {
                    Ok(_) => {
                        check_package(self.root, self.version, key, &entry)?;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        fs::rename(staged.path(), &target)?
                    }
                    Err(error) => return Err(error.into()),
                }
                (entry, target)
            }
        };
        if self
            .ancestors
            .iter()
            .any(|(url, commit, _)| url == &source.git && commit == &entry.commit)
        {
            let chain = self
                .ancestors
                .iter()
                .map(|(_, _, name)| name.as_str())
                .chain(std::iter::once(key))
                .collect::<Vec<_>>()
                .join(" -> ");
            bail!("Dependency cycle detected: {chain}");
        }
        let dependencies = if path.join(MANIFEST).exists() {
            read_manifest(&path)
                .with_context(|| format!("Invalid manifest in package `{key}`"))?
                .dependencies
        } else {
            BTreeMap::new()
        };
        if self.version == 1 && !dependencies.is_empty() {
            bail!("Version 1 lockfile cannot represent transitive dependencies; run `vectrune deps update`");
        }
        self.ancestors
            .push((source.git.clone(), entry.commit.clone(), key.to_string()));
        self.packages.insert(key.to_string(), entry);
        for (alias, dependency) in dependencies {
            self.install(&format!("{key}/{alias}"), &dependency)?;
        }
        self.ancestors.pop();
        Ok(())
    }
}

/// Install existing locked revisions, or resolve sources when creating/updating a lock.
pub fn install(root: &Path, update: bool, locked: bool) -> Result<()> {
    install_with_policy(root, update, locked, false)
}

/// Require a configured signer on every dependency edge when requested.
/// A transitive signer's identity is still selected by its parent package.
pub fn install_with_policy(
    root: &Path,
    update: bool,
    locked: bool,
    require_signed: bool,
) -> Result<()> {
    install_with_trusted_signers(root, update, locked, require_signed, &[])
}

/// Restrict every dependency to consumer-approved primary fingerprints.
/// A nonempty allowlist also requires signatures on every edge.
pub fn install_with_trusted_signers(
    root: &Path,
    update: bool,
    locked: bool,
    require_signed: bool,
    trusted_signers: &[String],
) -> Result<()> {
    let mut allowed = BTreeSet::new();
    for signer in trusted_signers {
        manifest::validate_fingerprint(signer).context("Invalid trusted signer")?;
        allowed.insert(signer.to_ascii_uppercase());
    }
    let root = root.canonicalize()?;
    let _guard = lock_mutations(&root)?;
    let manifest = read_manifest(&root)?;
    let lock_path = root.join(LOCKFILE);
    let existing = if lock_path.exists() {
        Some(read_lock(&root)?)
    } else {
        None
    };
    if locked && existing.is_none() {
        bail!("--locked requires an existing lockfile");
    }
    if !update {
        if let Some(lock) = &existing {
            require_matching(&manifest, lock)?;
        }
    }
    let cache = root.join(".vectrune").join("packages");
    fs::create_dir_all(&cache)?;
    let version = if update {
        2
    } else {
        existing.as_ref().map_or(2, |lock| lock.version)
    };
    let lock = Installer {
        root: &root,
        cache,
        version,
        previous: if update { None } else { existing.as_ref() },
        unlocked_root: None,
        require_signed: require_signed || !allowed.is_empty(),
        trusted_signers: &allowed,
        packages: BTreeMap::new(),
        ancestors: Vec::new(),
    }
    .resolve(&manifest)?;
    if !update && existing.as_ref().is_some_and(|existing| existing != &lock) {
        bail!(
            "Dependency lockfile graph differs from package manifests; run `vectrune deps update`"
        );
    }
    if existing.as_ref() != Some(&lock) {
        if locked {
            bail!("--locked prohibits lockfile changes");
        }
        persist(stage_toml(&root, &lock)?, &lock_path)?;
    }
    Ok(())
}

pub fn add(root: &Path, name: &str, dependency: Dependency) -> Result<()> {
    let root = root.canonicalize()?;
    let _guard = lock_mutations(&root)?;
    let manifest = with_dependency(&root, name, dependency)?;
    persist(stage_toml(&root, &manifest)?, &root.join(MANIFEST))
}

/// Add and install a catalog dependency, retaining all previously locked revisions.
pub(crate) fn add_installed(root: &Path, name: &str, dependency: Dependency) -> Result<()> {
    let root = root.canonicalize()?;
    let _guard = lock_mutations(&root)?;
    let manifest_path = root.join(MANIFEST);
    let lock_path = root.join(LOCKFILE);
    let previous = if lock_path.exists() {
        let lock = read_lock(&root)?;
        require_matching(&read_manifest(&root)?, &lock)?;
        Some(lock)
    } else {
        None
    };
    let manifest = with_dependency(&root, name, dependency)?;
    let cache = root.join(".vectrune/packages");
    fs::create_dir_all(&cache)?;
    let lock = Installer {
        root: &root,
        cache,
        version: 2,
        previous: previous.as_ref(),
        unlocked_root: Some(name),
        require_signed: false,
        trusted_signers: &BTreeSet::new(),
        packages: BTreeMap::new(),
        ancestors: Vec::new(),
    }
    .resolve(&manifest)?;
    if let Some(previous) = &previous {
        for (key, entry) in &previous.packages {
            if lock.packages.get(key) != Some(entry) {
                bail!("Previously locked dependency `{key}` changed; run `vectrune deps update`");
            }
        }
    }
    let next_manifest = stage_toml(&root, &manifest)?;
    let next_lock = stage_toml(&root, &lock)?;
    let previous_manifest = if manifest_path.exists() {
        let mut backup = tempfile::NamedTempFile::new_in(&root)?;
        std::io::copy(&mut fs::File::open(&manifest_path)?, &mut backup)?;
        Some(backup)
    } else {
        None
    };
    persist(next_manifest, &manifest_path)?;
    if let Err(error) = persist(next_lock, &lock_path) {
        match previous_manifest {
            Some(backup) => persist(backup, &manifest_path),
            None => fs::remove_file(&manifest_path).map_err(Into::into),
        }
        .context("Cannot restore the previous dependency manifest")?;
        return Err(error);
    }
    Ok(())
}

fn lock_mutations(root: &Path) -> Result<fs::File> {
    validate_cache(root)?;
    let directory = root.join(".vectrune");
    fs::create_dir_all(&directory)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(directory.join("dependencies.lock"))?;
    lock.lock().context("Cannot lock project dependency files")?;
    Ok(lock)
}

fn with_dependency(root: &Path, name: &str, dependency: Dependency) -> Result<Manifest> {
    manifest::validate_name(name)?;
    dependency.validate()?;
    let path = root.join(MANIFEST);
    let mut manifest = if path.exists() {
        read_manifest(root)?
    } else {
        Manifest::default()
    };
    if manifest.dependencies.contains_key(name) {
        bail!("Dependency `{name}` already exists");
    }
    manifest.dependencies.insert(name.to_string(), dependency);
    Ok(manifest)
}

fn stage_toml(root: &Path, value: &impl serde::Serialize) -> Result<tempfile::NamedTempFile> {
    let contents = toml::to_string_pretty(value)?;
    let mut file = tempfile::NamedTempFile::new_in(root)?;
    file.write_all(contents.as_bytes())?;
    Ok(file)
}

fn persist(file: tempfile::NamedTempFile, path: &Path) -> Result<()> {
    file.persist(path)
        .map_err(|error| error.error)
        .with_context(|| format!("Cannot write {}", path.display()))?;
    Ok(())
}

/// Read the selected revision's declared name without running package code.
pub fn dependency_name(source: &Dependency) -> Result<String> {
    let staged = tempfile::tempdir()?;
    git::extract(source, None, staged.path()).context("Cannot discover dependency name")?;
    if staged.path().join(MANIFEST).exists() {
        let manifest = read_manifest(staged.path())?;
        if let Some(native) = manifest.native {
            return Ok(native.owner);
        }
        if let Some(package) = manifest.package {
            return Ok(package.name);
        }
    }
    let repository = source.git.split_once("://").unwrap().1.trim_end_matches('/');
    let (_, name) = repository.rsplit_once('/').context("Pass --name to set the dependency alias")?;
    let name = name.strip_suffix(".git").unwrap_or(name).to_ascii_lowercase();
    manifest::validate_name(&name).context("Pass --name to set the dependency alias")?;
    Ok(name)
}
