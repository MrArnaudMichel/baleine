#!/usr/bin/env python3
"""Tag a release and prepare the files of the Flathub submission.

    build-aux/release.py [VERSION] [--push]
    build-aux/release.py --check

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
every push to main whose Cargo.toml version has no tag yet: the tag is
created there, on the squash commit, never locally.

--check  creates no tag and works on any branch: it runs the checks of step 1
         (except the branch), builds HEAD from the local clone with
         org.flatpak.Builder as Flathub does (screenshots mirrored into the
         OSTree repository), then runs flatpak-builder-lint on the submission
         manifest and on the repository. Everything is in flathub/.check/.
"""

import argparse
import gzip
import json
import platform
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
OSTREE = ["flatpak", "run", "--command=ostree", "org.flatpak.Builder"]
FLATHUB_MEDIA = "https://dl.flathub.org/media/"
# appstreamcli 1.2 writes mirrored media as paths relative to the catalogue's
# media_baseurl, while flatpak-builder-lint compares the paths themselves with
# the Flathub media URL. The Flathub pipeline skips this check for test
# builds, so it only fails locally.
LOCAL_MIRROR_ERRORS = {"appstream-external-screenshot-url", "appstream-remote-icon-not-mirrored"}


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


def check_tree(require_main=True):
    if git("status", "--porcelain", "--untracked-files=no"):
        fail("the working tree has uncommitted changes (only committed files are built)")
    branch = git("branch", "--show-current")
    if require_main and branch != "main":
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
    """The manifest of build-aux/, its "dir" source replaced by a Git one."""
    manifest = json.loads(MANIFEST.read_text())
    module = next((m for m in manifest["modules"]
                   if isinstance(m, dict) and m.get("name") == MODULE), None)
    if module is None:
        fail(f"no module '{MODULE}' in {MANIFEST.relative_to(ROOT)}")
    sources = [s for s in module["sources"]
               if not (isinstance(s, dict) and s.get("type") == "dir")]
    git_source = {"type": "git", "url": url}
    if tag:
        git_source["tag"] = tag
    git_source["commit"] = commit
    module["sources"] = [git_source] + sources
    return manifest


def write_manifest(directory, manifest):
    directory.mkdir(parents=True, exist_ok=True)
    path = directory / f"{APP_ID}.json"
    with open(path, "w") as f:
        json.dump(manifest, f, indent=2, ensure_ascii=False)
        f.write("\n")
    shutil.copyfile(CARGO_SOURCES, directory / "cargo-sources.json")
    return path


def check_build(version):
    commit = git("rev-parse", "HEAD")
    check_dir = OUT / ".check"
    # Linted: the manifest as it will be submitted (the tag does not exist
    # yet, it is only checked by flatpak-builder, not by the linter).
    manifest = write_manifest(check_dir, submission_manifest(UPSTREAM, f"v{version}", commit))
    # Built: the same manifest fetching HEAD from a bare clone of the local
    # repository, so nothing has to be pushed. A sandboxed build only accepts
    # local URLs inside the manifest directory, hence the clone.
    clone = check_dir / "baleine.git"
    shutil.rmtree(clone, ignore_errors=True)
    run("git", "clone", "--bare", "--quiet", str(ROOT), str(clone))
    local = check_dir / "local.json"
    local.write_text(json.dumps(submission_manifest(clone.as_uri(), None, commit), indent=2) + "\n")

    run(*BUILDER, "--force-clean", "--sandbox", "--user", "--install-deps-from=flathub",
        "--ccache", f"--mirror-screenshots-url={FLATHUB_MEDIA}",
        "--state-dir=.flatpak-builder", "--repo=repo", "build-dir", local.name, cwd=check_dir)
    # Flathub serves the mirrored screenshots from this OSTree branch; without
    # it the repo lint reports appstream-screenshots-not-mirrored-in-ostree.
    run(*OSTREE, "commit", "--repo=repo", "--canonical-permissions",
        f"--branch=screenshots/{platform.machine()}", "build-dir/files/share/app-info/media",
        capture=True, cwd=check_dir)
    print(f"Built {commit} in {check_dir.relative_to(ROOT)}/")

    # The expected warning is finish-args-flatpak-spawn-access (exception
    # requested in the PR); warnings do not fail the check.
    lint("manifest", manifest.name, check_dir)
    catalogue = check_dir / "build-dir/files/share/app-info/xmls" / f"{APP_ID}.xml.gz"
    with gzip.open(catalogue) as f:
        mirrored = ET.parse(f).getroot().get("media_baseurl") == FLATHUB_MEDIA
    lint("repo", "repo", check_dir, tolerated=LOCAL_MIRROR_ERRORS if mirrored else set())


def lint(kind, target, cwd, tolerated=frozenset()):
    result = subprocess.run([*LINT, kind, target], cwd=cwd, text=True, stdout=subprocess.PIPE)
    report = json.loads(result.stdout) if result.stdout.strip() else {}
    print(f"flatpak-builder-lint {kind}:")
    print(json.dumps(report, indent=4) if report else "  no errors, no warnings")
    errors = set(report.get("errors", []))
    if errors & tolerated:
        print(f"  ignored (screenshots and icons mirrored under {FLATHUB_MEDIA}): "
              + ", ".join(sorted(errors & tolerated)))
    if errors - tolerated or (result.returncode != 0 and not errors):
        fail(f"flatpak-builder-lint {kind} reported errors")


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("version", nargs="?", help="defaults to the version in Cargo.toml")
    parser.add_argument("--push", action="store_true", help="push the tag to origin")
    parser.add_argument("--check", action="store_true",
                        help="build HEAD and lint it like Flathub, without tagging")
    args = parser.parse_args()
    if args.check and args.push:
        parser.error("--check creates no tag, there is nothing to push")

    version = check_versions(args.version)
    check_tree(require_main=not args.check)
    if args.check:
        check_build(version)
        print("Build and lint passed")
        return

    tag, commit = make_tag(version)
    write_manifest(OUT, submission_manifest(UPSTREAM, tag, commit))
    print(f"Submission files written to {OUT.relative_to(ROOT)}/ ({tag} = {commit})")

    if args.push:
        run("git", "push", "origin", tag)
    else:
        print(f"Push when ready: git push origin {tag}")


if __name__ == "__main__":
    main()
