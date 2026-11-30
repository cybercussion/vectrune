"""Validate the official catalog and generate its Rune-Web view data."""
import argparse
import json
from pathlib import Path
import re
from urllib.parse import urlsplit

SITE = Path(__file__).resolve().parent
CATALOG = SITE / "artifacts/index.json"
GENERATED = SITE / "parts/artifacts.generated.rune"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def check_https(url):
    parsed = urlsplit(url)
    require(parsed.scheme == "https" and parsed.hostname and not parsed.username
            and not parsed.password and not any(ch.isspace() for ch in url),
            f"Expected an absolute HTTPS URL: {url}")


def sync_catalog(write=False):
    raw = CATALOG.read_bytes()
    require(len(raw) <= 1024 * 1024, "Artifact catalog exceeds 1 MiB")
    index = json.loads(raw.decode("utf-8"))
    require(type(index["schema_version"]) is int and index["schema_version"] == 1,
            "Unsupported artifact catalog version")
    require(isinstance(index["name"], str) and index["name"].strip(), "Catalog needs a name")
    ids = set()
    cards = []
    for package in index["packages"]:
        name = package["id"]
        require(re.fullmatch(r"[a-z0-9_-]{1,64}", name) and name not in ids,
                f"Invalid or duplicate package ID: {name}")
        ids.add(name)
        for field in ("name", "summary"):
            require(isinstance(package[field], str) and package[field].strip(),
                    f"Missing {field} for {name}")
        require(package["kind"] in ("rune", "native"), f"Invalid package kind: {name}")
        check_https(package["git"])
        check_https(package["homepage"])
        documentation = package["documentation"]
        check_https(documentation["url"])
        check_https(documentation["source"])
        require(urlsplit(documentation["source"]).path.endswith(".rune"),
                f"Usage guide source must be a .rune file for {name}")
        versions = {}
        for release in package["releases"]:
            version = release["version"]
            require(version not in versions, f"Duplicate version {version} for {name}")
            require(re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:[+-][0-9A-Za-z.+-]+)?", version),
                    f"Invalid version {version} for {name}")
            require(re.fullmatch(r"(?:[0-9a-f]{40}|[0-9a-f]{64})", release["commit"]),
                    f"Invalid Git commit for {name} {version}")
            check_https(release["url"])
            versions[version] = release
        default = package["default_version"]
        require(default in versions, f"Missing default release for {name}")
        translations = package.get("translations", {})
        cards.append({
            "id": name, "name": package["name"], "kind": package["kind"],
            "release": versions[default], "homepage": package["homepage"],
            "documentation": documentation,
            "summary": {locale: translations.get(locale, package["summary"]) for locale in ("en", "es", "fr")},
            "install": f"vectrune deps add {name}",
        })
    data = json.dumps(cards, ensure_ascii=False, separators=(",", ":"))
    generated = (
        "# Generated from teaching_website/artifacts/index.json. Do not edit.\n"
        "@Logic/teaching\nstate:\n"
        f"    artifact_packages = {data}\n"
    )
    if write:
        GENERATED.write_text(generated, encoding="utf-8")
    else:
        require(GENERATED.read_text(encoding="utf-8") == generated,
                "Stale artifact data; run python3 teaching_website/artifacts_metadata.py --write")
    return index


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--write", action="store_true")
    sync_catalog(parser.parse_args().write)
