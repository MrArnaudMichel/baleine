#!/usr/bin/env python3
"""Tag a release and prepare the files of the Flathub submission.

    build-aux/release.py [VERSION] [--push] [--check]

VERSION defaults to the version in Cargo.toml and must match it, as well as
the first <release> of the AppStream metainfo. The script:

1. checks that the working tree is clean, that HEAD is on main, that
   Cargo.lock is up to date and that build-aux/cargo-sources.json matches it;
2. creates the annotated tag vVERSION on HEAD (kept if it already points
   there, so the script can be run again);
3. writes flathub/fr.arnaudmichel.baleine.json, the manifest of
   build-aux/ with its "dir" source replaced by the Git tag and its commit
   (Flathub refuses "dir" sources), and flathub/cargo-sources.json. These are
   the two files to put at the root of the flathub/flathub pull request.

--push   pushes the tag to origin (main is protected: it only changes
         through pull requests).

On GitHub, .github/workflows/release.yml runs this script with --push on
every push to main whose Cargo.toml version has no tag yet.
--check  builds the submission manifest with org.flatpak.Builder, from the
         local clone (no push needed), and runs flatpak-builder-lint on the
         manifest and on the resulting repository.
"""

import argparse
import json
import shutil
import subprocess
import sys
import tempfile
import tomllib
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
APP_ID = "fr.arnaudmichel.baleine"
MODULE = "baleine"
UPSTREAM = "https://github.com/MrArnaudMichel/baleine.git"
MANIFEST = ROOT / "build-aux" / f"{APP_ID}.json"
METAINFO = ROOT / "data" / f"{APP_ID}.metainfo.xml.in"
CARGO_SOURCES = ROOT / "build-aux" / "cargo-sources.json"
OUT = ROOT / "flathub"
BUILDER = ["flatpak", "run", "org.flatpak.Builder"]
LINT = ["flatpak", "run", "--command=flatpak-builder-lint", "org.flatpak.Builder"]


def fail(message):
    sys.exit(f"error: {message}")


def run(*args, capture=False, cwd=ROOT):
    result = subprocess.run(args, cwd=cwd, text=True,
                            stdout=subprocess.PIPE if capture else None)
    if result.returncode != 0:
        fail(f"command failed: {' '.join(args)}")
    return result.stdout.strip() if capture else None


def git(*args):
    return run("git", *args, capture=True)


def check_versions(version):
    with open(ROOT / "Cargo.toml", "rb") as f:
        cargo_version = tomllib.load(f)["package"]["version"]
    version = version or cargo_version
    if version != cargo_version:
        fail(f"version {version} differs from Cargo.toml ({cargo_version})")

    release = ET.parse(METAINFO).getroot().find("releases/release")
    if release is None:
        fail(f"no <release> in {METAINFO.relative_to(ROOT)}")
    if release.get("version") != version:
        fail(f"the first <release> of {METAINFO.relative_to(ROOT)} is "
             f"{release.get('version')}, not {version}: add a <release> for it first")
    if not release.get("date"):
        fail(f"the <release> {version} has no date")
    return version


def check_tree():
    if git("status", "--porcelain", "--untracked-files=no"):
        fail("the working tree has uncommitted changes")
    branch = git("branch", "--show-current")
    if branch != "main":
        fail(f"HEAD is on '{branch or 'a detached HEAD'}', not on main")

    run("cargo", "metadata", "--locked", "--format-version", "1", capture=True)

    with tempfile.TemporaryDirectory() as tmp:
        fresh = Path(tmp) / "cargo-sources.json"
        run(sys.executable, "build-aux/generate-cargo-sources.py", "Cargo.lock", str(fresh),
            capture=True)
        if fresh.read_text() != CARGO_SOURCES.read_text():
            fail("build-aux/cargo-sources.json is out of date: run\n"
                 "  python3 build-aux/generate-cargo-sources.py Cargo.lock build-aux/cargo-sources.json\n"
                 "and commit it")


def make_tag(version):
    tag = f"v{version}"
    head = git("rev-parse", "HEAD")
    existing = subprocess.run(["git", "rev-parse", "-q", "--verify", f"refs/tags/{tag}"],
                              cwd=ROOT, capture_output=True, text=True)
    if existing.returncode == 0:
        if git("rev-parse", f"{tag}^{{commit}}") != head:
            fail(f"tag {tag} already exists on another commit")
        print(f"Tag {tag} already on HEAD, kept")
    else:
        run("git", "tag", "-a", tag, "-m", f"Baleine {version}")
        print(f"Tag {tag} created")
    return tag, git("rev-parse", f"{tag}^{{commit}}")


def submission_manifest(url, tag, commit):
    manifest = json.loads(MANIFEST.read_text())
    module = next((m for m in manifest["modules"]
                   if isinstance(m, dict) and m.get("name") == MODULE), None)
    if module is None:
        fail(f"no module '{MODULE}' in {MANIFEST.relative_to(ROOT)}")
    sources = [s for s in module["sources"]
               if not (isinstance(s, dict) and s.get("type") == "dir")]
    module["sources"] = [{"type": "git", "url": url, "tag": tag, "commit": commit}] + sources
    return manifest


def write_manifest(directory, manifest):
    directory.mkdir(parents=True, exist_ok=True)
    path = directory / f"{APP_ID}.json"
    with open(path, "w") as f:
        json.dump(manifest, f, indent=2, ensure_ascii=False)
        f.write("\n")
    shutil.copyfile(CARGO_SOURCES, directory / "cargo-sources.json")
    return path


def check_build(tag, commit, manifest_path):
    # Same manifest, but fetching the tag from the local clone, so the build
    # tests exactly what was tagged without needing the push.
    check_dir = OUT / ".check"
    local = write_manifest(check_dir, submission_manifest(ROOT.as_uri(), tag, commit))
    run(*BUILDER, "--force-clean", "--sandbox", "--user", "--install-deps-from=flathub",
        "--ccache", "--state-dir=.flatpak-builder", "--repo=repo", "build-dir", local.name,
        cwd=check_dir)
    run(*LINT, "manifest", str(manifest_path))
    # Fails with appstream-*screenshots* as long as the GitHub repository is
    # private: the screenshot URLs of the metainfo cannot be downloaded.
    run(*LINT, "repo", "repo", cwd=check_dir)


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("version", nargs="?", help="defaults to the version in Cargo.toml")
    parser.add_argument("--push", action="store_true", help="push the tag to origin")
    parser.add_argument("--check", action="store_true",
                        help="build and lint the submission with org.flatpak.Builder")
    args = parser.parse_args()

    version = check_versions(args.version)
    check_tree()
    tag, commit = make_tag(version)
    manifest_path = write_manifest(OUT, submission_manifest(UPSTREAM, tag, commit))
    print(f"Submission files written to {OUT.relative_to(ROOT)}/ ({tag} = {commit})")

    if args.check:
        check_build(tag, commit, manifest_path)
        print("Build and lint passed")
    if args.push:
        run("git", "push", "origin", tag)
    else:
        print(f"Push when ready: git push origin {tag}")


if __name__ == "__main__":
    main()
