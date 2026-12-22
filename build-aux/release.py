#!/usr/bin/env python3
"""Tag a release and prepare the files of the Flathub submission.

    build-aux/release.py [VERSION] [--push] [--sign]
    build-aux/release.py --verify
    build-aux/release.py --check

VERSION defaults to the version in Cargo.toml and must match it, as well as
the first <release> of the AppStream metainfo. The script:

1. checks the release metadata (see --verify), then that the working
   tree is clean, that HEAD is on main, that
   Cargo.lock is up to date and that build-aux/cargo-sources.json matches it;
2. creates the annotated tag vVERSION on HEAD, whose message is the release
   notes of CHANGELOG.md; it refuses a version that is already tagged;
3. writes flathub/fr.arnaudmichel.baleine.json, the manifest of
   build-aux/ with its "dir" source replaced by the Git tag and its commit
   (Flathub refuses "dir" sources), and flathub/cargo-sources.json. These are
   the two files to put at the root of the flathub/flathub pull request.

--push   pushes the tag to origin (main is protected: it only changes
         through pull requests).
--sign   signs the tag (git tag -s, with the key of user.signingkey and
         gpg.format of the git configuration).

--verify only checks the release metadata, on any branch, without building:
         - Cargo.toml and the first <release> of the metainfo have the same
           version, greater than every existing tag, and newer than the
           <release> after it;
         - that <release> has a date (YYYY-MM-DD, not in the future, not
           before the previous release) and a non-empty <description>;
         - CHANGELOG.md has a "## [VERSION] - DATE" section with the same
           date and some content;
         - unless the version is the latest tag (nothing to release), no tag
           and no GitHub Release (checked with gh, when available) exist for
           it yet.
         The pull request workflow runs it, so a release that would be refused
         on main is flagged before the merge.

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
import datetime
import json
import re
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
CHANGELOG = ROOT / "CHANGELOG.md"
OUT = ROOT / "flathub"
BUILDER = ["flatpak", "run", "org.flatpak.Builder"]
LINT = ["flatpak", "run", "--command=flatpak-builder-lint", "org.flatpak.Builder"]
OSTREE = ["flatpak", "run", "--command=ostree", "org.flatpak.Builder"]
FLATHUB_MEDIA = "https://dl.flathub.org/media/"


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


def parse_version(text):
    match = re.fullmatch(r"(\d+)\.(\d+)\.(\d+)", text or "")
    if not match:
        fail(f"'{text}' is not a MAJOR.MINOR.PATCH version")
    return tuple(int(n) for n in match.groups())


def tagged_versions():
    tags = git("tag", "--list", "v*").split()
    return sorted(parse_version(t[1:]) for t in tags if re.fullmatch(r"v\d+\.\d+\.\d+", t))


def changelog_notes(version):
    """The body of the "## [VERSION] - DATE" section of CHANGELOG.md, and its date."""
    if not CHANGELOG.exists():
        fail("CHANGELOG.md is missing")
    text = CHANGELOG.read_text()
    heading = re.search(rf"^## \[{re.escape(version)}\] - (\S+)[ \t]*$", text, re.MULTILINE)
    if not heading:
        fail(f"CHANGELOG.md has no '## [{version}] - YYYY-MM-DD' section")
    rest = text[heading.end():]
    following = re.search(r"^## ", rest, re.MULTILINE)
    body = rest[:following.start() if following else len(rest)]
    # Drop link definitions ("[0.1.0]: https://...") at the end of the file.
    body = re.sub(r"^\[[^\]]+\]:\s*\S+\s*$", "", body, flags=re.MULTILINE).strip()
    if not body:
        fail(f"the CHANGELOG.md section of {version} is empty")
    return heading.group(1), body


def check_versions(version):
    """Check every piece of release metadata; return the version."""
    with open(ROOT / "Cargo.toml", "rb") as f:
        cargo_version = tomllib.load(f)["package"]["version"]
    version = version or cargo_version
    if version != cargo_version:
        fail(f"version {version} differs from Cargo.toml ({cargo_version})")
    current = parse_version(version)

    name = METAINFO.relative_to(ROOT)
    releases = ET.parse(METAINFO).getroot().findall("releases/release")
    if not releases:
        fail(f"no <release> in {name}")
    release = releases[0]
    if release.get("version") != version:
        fail(f"the first <release> of {name} is {release.get('version')}, not {version}: "
             f"add a <release> for {version} first (newest first)")

    date_text = release.get("date") or ""
    try:
        date = datetime.date.fromisoformat(date_text)
    except ValueError:
        fail(f"the <release> {version} of {name} has no valid date (YYYY-MM-DD): '{date_text}'")
    if date > datetime.date.today():
        fail(f"the <release> {version} is dated {date}, in the future")

    description = release.find("description")
    if description is None or not "".join(description.itertext()).strip():
        fail(f"the <release> {version} of {name} has no <description>: "
             "write its release notes (shown by GNOME Software and Flathub)")

    if len(releases) > 1:
        previous = releases[1]
        if parse_version(previous.get("version")) >= current:
            fail(f"the <release> {version} is not newer than the one after it "
                 f"({previous.get('version')}): releases are listed newest first")
        if previous.get("date") and date < datetime.date.fromisoformat(previous.get("date")):
            fail(f"the <release> {version} ({date}) is older than {previous.get('version')} "
                 f"({previous.get('date')}): did you forget to update its date?")

    changelog_date, _ = changelog_notes(version)
    if changelog_date != date_text:
        fail(f"CHANGELOG.md dates {version} {changelog_date}, the metainfo {date_text}")

    tags = tagged_versions()
    if tags and current < tags[-1]:
        fail(f"version {version} is older than the latest tag v{'.'.join(map(str, tags[-1]))}")
    return version


def released(version):
    """Whether a tag or a GitHub Release already exists for VERSION."""
    tag = f"v{version}"
    found = []
    if subprocess.run(["git", "rev-parse", "-q", "--verify", f"refs/tags/{tag}"],
                      cwd=ROOT, capture_output=True).returncode == 0:
        found.append(f"the tag {tag}")
    if shutil.which("gh"):
        view = subprocess.run(["gh", "release", "view", tag, "--json", "tagName"],
                              cwd=ROOT, capture_output=True, text=True)
        if view.returncode == 0:
            found.append(f"the GitHub Release {tag}")
    return found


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


def make_tag(version, sign):
    tag = f"v{version}"
    found = released(version)
    if found:
        fail(f"{' and '.join(found)} already exist: bump the version in Cargo.toml, "
             "the metainfo and CHANGELOG.md for a new release")
    _, notes = changelog_notes(version)
    run("git", "tag", "-s" if sign else "-a", tag, "-m", f"Baleine {version}\n\n{notes}")
    print(f"Tag {tag} created{' and signed' if sign else ''}")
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
        # Like flathub-build: mirror the screenshots, and write full media URLs
        # in the catalogue (the default policy writes paths relative to
        # media_baseurl, which the linter rejects).
        "--ccache", "--compose-url-policy=full", f"--mirror-screenshots-url={FLATHUB_MEDIA}",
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
    lint("repo", "repo", check_dir)


def lint(kind, target, cwd):
    result = subprocess.run([*LINT, kind, target], cwd=cwd, text=True, stdout=subprocess.PIPE)
    report = json.loads(result.stdout) if result.stdout.strip() else {}
    print(f"flatpak-builder-lint {kind}:")
    print(json.dumps(report, indent=4) if report else "  no errors, no warnings")
    if report.get("errors") or result.returncode != 0:
        fail(f"flatpak-builder-lint {kind} reported errors")


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("version", nargs="?", help="defaults to the version in Cargo.toml")
    parser.add_argument("--push", action="store_true", help="push the tag to origin")
    parser.add_argument("--sign", action="store_true", help="sign the tag")
    parser.add_argument("--check", action="store_true",
                        help="build HEAD and lint it like Flathub, without tagging")
    parser.add_argument("--verify", action="store_true",
                        help="only check the release metadata")
    parser.add_argument("--notes", action="store_true",
                        help="print the CHANGELOG.md notes of the version")
    args = parser.parse_args()
    modes = [m for m in ("check", "verify", "notes") if getattr(args, m)]
    if len(modes) > 1:
        parser.error("--check, --verify and --notes exclude each other")
    if modes and (args.push or args.sign):
        parser.error(f"--{modes[0]} creates no tag")

    if args.notes:
        print(changelog_notes(check_versions(args.version))[1])
        return

    version = check_versions(args.version)
    if args.verify:
        tags = tagged_versions()
        if tags and parse_version(version) == tags[-1]:
            print(f"{version} is already released: nothing to release, metadata consistent")
        elif found := released(version):
            fail(f"{' and '.join(found)} already exist for {version}")
        else:
            print(f"Release {version} ready")
        return
    check_tree(require_main=not args.check)
    if args.check:
        check_build(version)
        print("Build and lint passed")
        return

    tag, commit = make_tag(version, args.sign)
    write_manifest(OUT, submission_manifest(UPSTREAM, tag, commit))
    print(f"Submission files written to {OUT.relative_to(ROOT)}/ ({tag} = {commit})")

    if args.push:
        run("git", "push", "origin", tag)
    else:
        print(f"Push when ready: git push origin {tag}")


if __name__ == "__main__":
    main()
