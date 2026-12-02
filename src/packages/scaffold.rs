use super::{manifest::validate_name, stage_toml, Manifest, MANIFEST};
use anyhow::{ensure, Context, Result};
use chrono::{Datelike, Utc};
use std::{fs, io::Write, path::Path};

pub(crate) fn create(directory: &Path, name: &str, copyright_holder: Option<&str>) -> Result<()> {
    validate_name(name)?;
    if let Some(holder) = copyright_holder {
        ensure!(
            !holder.trim().is_empty() && !holder.chars().any(char::is_control),
            "The MIT copyright holder must be a nonempty single line"
        );
    }
    let license_field = if copyright_holder.is_some() {
        "license = \"MIT\"\n"
    } else {
        ""
    };
    let route = format!("{name}.rune");
    let manifest: Manifest = toml::from_str(&format!(
        "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nreadme = \"README.md\"\n{license_field}\n[exports]\n{name} = \"{route}\"\n"
    ))?;
    manifest.validate()?;
    let source = format!("#!RUNE\n\n@Route/GET/{name}\nrun:\n    respond 200 \"OK\"\n");
    let test = format!(
        r#"#!RUNE
import "../{route}"

@App
name = {name} smoke test
type = REST

@Test/SampleRoute
run:
    request = {{ method: "GET", path: "/{name}" }}
    res = test-request request
    assert res.status == 200
    assert res.text == "OK"
"#
    );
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

Run the smoke test with `vectrune test tests/smoke.test.rune`.

Edit the [usage guide](docs/usage.rune), including the example repository URL,
and preview it with `vectrune docs/usage.rune -o html > usage.html`.
To publish it, select **GitHub Actions** under **Settings → Pages → Source**.
Push `main` before pushing the first release tag. If the first deployment
doesn't start, open **Actions → Publish usage guide → Run workflow** on
`main`. For a different default branch, update the Pages workflow trigger.

[List this package in the official catalog](https://vectrune.com/artifacts/authoring/).
After the first listing, the generated GitHub workflow can open catalog pull
requests for published releases. Set the `VECTRUNE_CATALOG_TOKEN` secret on
this repository and use a credential that can push to a catalog fork and
open a public pull request. Set `VECTRUNE_CATALOG_FORK` if your fork uses a
different owner or name. Set `VECTRUNE_CATALOG_PROMOTE` to `true` to propose
moving the catalog default to new stable releases.
"#
    );
    fs::create_dir(directory)
        .with_context(|| format!("Cannot create starter directory {}", directory.display()))?;
    for subdirectory in [".github/workflows", "docs", "tests"] {
        fs::create_dir_all(directory.join(subdirectory))?;
    }
    let workflow = include_str!("templates/catalog-release.yml").replace("__PACKAGE_ID__", name);
    let pages =
        include_str!("templates/pages.yml").replace("__VERSION__", env!("CARGO_PKG_VERSION"));
    let guide = include_str!("templates/usage.rune").replace("__NAME__", name);
    let staged = stage_toml(directory, &manifest)?;
    staged
        .persist_noclobber(directory.join(MANIFEST))
        .map_err(|error| error.error)?;
    let mut files = vec![
        (route.as_str(), source.as_str()),
        ("README.md", readme.as_str()),
        (".gitignore", ".vectrune/\n"),
        (".github/workflows/catalog-release.yml", workflow.as_str()),
        (".github/workflows/pages.yml", pages.as_str()),
        ("docs/usage.rune", guide.as_str()),
        ("tests/smoke.test.rune", test.as_str()),
    ];
    let license = copyright_holder.map(|holder| {
        include_str!("../../LICENSE").replacen(
            "Copyright (c) 2026 David Thomas",
            &format!("Copyright (c) {} {}", Utc::now().year(), holder.trim()),
            1,
        )
    });
    if let Some(license) = &license {
        files.push(("LICENSE", license));
    }
    for (path, contents) in files {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(directory.join(path))?;
        file.write_all(contents.as_bytes())?;
    }
    Ok(())
}
