#!/usr/bin/env python3
"""Generate cargo-sources.json for flatpak-builder from Cargo.lock.

Every crate is downloaded by flatpak-builder from static.crates.io and
vendored into $CARGO_HOME, so the Flatpak build runs without network access
(as required on Flathub). Only crates.io dependencies are supported, which is
all Baleine uses. No third-party Python module is needed.

Usage: build-aux/generate-cargo-sources.py [Cargo.lock] [output.json]
"""

import json
import sys
import tomllib

lock_path = sys.argv[1] if len(sys.argv) > 1 else "Cargo.lock"
out_path = sys.argv[2] if len(sys.argv) > 2 else "build-aux/cargo-sources.json"

with open(lock_path, "rb") as f:
    lock = tomllib.load(f)

VENDOR = "cargo/vendor"
sources = []
for pkg in lock.get("package", []):
    source = pkg.get("source", "")
    if not source:
        continue  # the local crate itself
    if not source.startswith("registry+https://github.com/rust-lang/crates.io-index"):
        sys.exit(f"unsupported source for {pkg['name']}: {source}")
    name, version, checksum = pkg["name"], pkg["version"], pkg["checksum"]
    dest = f"{VENDOR}/{name}-{version}"
    sources.append({
        "type": "archive",
        "archive-type": "tar-gzip",
        "url": f"https://static.crates.io/crates/{name}/{name}-{version}.crate",
        "sha256": checksum,
        "dest": dest,
    })
    sources.append({
        "type": "inline",
        "contents": json.dumps({"package": checksum, "files": {}}),
        "dest": dest,
        "dest-filename": ".cargo-checksum.json",
    })

sources.append({
    "type": "inline",
    "contents": (
        "[source.vendored-sources]\n"
        f'directory = "{VENDOR}"\n\n'
        "[source.crates-io]\n"
        'replace-with = "vendored-sources"\n'
    ),
    "dest": "cargo",
    "dest-filename": "config.toml",
})

with open(out_path, "w") as f:
    json.dump(sources, f, indent=2)
    f.write("\n")
print(f"{len(sources) // 2} crates written to {out_path}")
