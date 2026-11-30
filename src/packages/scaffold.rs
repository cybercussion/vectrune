use super::{manifest::validate_name, stage_toml, Manifest, MANIFEST};
use anyhow::{Context, Result};
use std::{fs, io::Write, path::Path};

pub(crate) fn create(directory: &Path, name: &str) -> Result<()> {
    validate_name(name)?;
    let route = format!("{name}.rune");
    let manifest: Manifest = toml::from_str(&format!(
        "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nreadme = \"README.md\"\n\n[exports]\n{name} = \"{route}\"\n"
    ))?;
    manifest.validate()?;
    let source = format!("#!RUNE\n\n@Route/GET/{name}\nrun:\n    respond 200 \"OK\"\n");
    let readme = format!(
        r#"# {name}

This Rune package adds a sample `GET /{name}` route.

Publish this directory in a Git repository and tag the first release.
Replace the URL below with your repository.

```sh
vectrune deps add https://example.com/your/repository.git --tag v0.1.0
vectrune deps install
```

Import the package in your REST app with `import "pkg:{name}/{route}"`.

[List this package in the official catalog](https://vectrune.com/artifacts/authoring/).
"#
    );
    fs::create_dir(directory)
        .with_context(|| format!("Cannot create starter directory {}", directory.display()))?;
    let staged = stage_toml(directory, &manifest)?;
    staged
        .persist_noclobber(directory.join(MANIFEST))
        .map_err(|error| error.error)?;
    for (path, contents) in [
        (route.as_str(), source.as_str()),
        ("README.md", readme.as_str()),
        (".gitignore", ".vectrune/\n"),
    ] {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(directory.join(path))?;
        file.write_all(contents.as_bytes())?;
    }
    Ok(())
}
