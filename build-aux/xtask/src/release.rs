//! `cargo xtask release`: tag a release and prepare the files of the Flathub
//! submission.
//!
//!     cargo xtask release [VERSION] [--push] [--sign]
//!     cargo xtask release --verify | --check | --notes
//!
//! VERSION defaults to the version in Cargo.toml and must match it, as well
//! as the first <release> of the AppStream metainfo. The command:
//!
//! 1. checks the release metadata (see --verify), then that the working tree
//!    is clean, that HEAD is on main, that Cargo.lock is up to date and that
//!    build-aux/cargo-sources.json matches it;
//! 2. creates the annotated tag vVERSION on HEAD, whose message is the
//!    release notes of CHANGELOG.md; it refuses a version already tagged;
//! 3. writes flathub/fr.arnaudmichel.baleine.json, the manifest of build-aux/
//!    with its "dir" source replaced by the Git tag and its commit (Flathub
//!    refuses "dir" sources), and flathub/cargo-sources.json.
//!
//! --push   pushes the tag to origin (main only changes through pull
//!          requests).
//! --sign   signs the tag (git tag -s, with user.signingkey and gpg.format).
//!
//! --verify only checks the release metadata, on any branch, without
//!          building:
//!          - Cargo.toml and the first <release> of the metainfo have the
//!            same version, not older than the latest tag, and newer than
//!            the <release> after it;
//!          - that <release> has a date (YYYY-MM-DD, not in the future, not
//!            before the previous release) and a non-empty <description>;
//!          - CHANGELOG.md has a "## [VERSION] - DATE" section with the same
//!            date and some content;
//!          - unless the version is the latest tag (nothing to release), no
//!            tag and no GitHub Release (checked with gh, when available)
//!            exist for it yet.
//!          The pull request workflow runs it, so a release that would be
//!          refused on main is flagged before the merge.
//!
//! On GitHub, .github/workflows/release.yml runs it with --push on every
//! push to main whose Cargo.toml version has no tag yet: the tag is created
//! there, on the squash commit, never locally.
//!
//! --check  creates no tag and works on any branch: it runs the checks of
//!          step 1 (except the branch), builds HEAD from the local clone with
//!          org.flatpak.Builder as Flathub does (screenshots mirrored into
//!          the OSTree repository), then runs flatpak-builder-lint on the
//!          submission manifest and on the repository, in flathub/.check/.
//!
//! --notes  prints the CHANGELOG.md notes of the version.

use crate::{fail, output, read, root, run as run_cmd, succeeds, write};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;

const APP_ID: &str = "fr.arnaudmichel.baleine";
const MODULE: &str = "baleine";
const UPSTREAM: &str = "https://github.com/MrArnaudMichel/baleine.git";
const FLATHUB_MEDIA: &str = "https://dl.flathub.org/media/";

type Version = (u32, u32, u32);

pub fn run(args: &[String]) {
    let mut version = None;
    let (mut push, mut sign, mut check, mut verify, mut notes) = (false, false, false, false, false);
    for a in args {
        match a.as_str() {
            "--push" => push = true,
            "--sign" => sign = true,
            "--check" => check = true,
            "--verify" => verify = true,
            "--notes" => notes = true,
            v if !v.starts_with('-') && version.is_none() => version = Some(v.to_string()),
            other => fail(&format!("unexpected argument '{other}'")),
        }
    }
    let modes: Vec<&str> = [("check", check), ("verify", verify), ("notes", notes)]
        .iter()
        .filter(|(_, on)| *on)
        .map(|(m, _)| *m)
        .collect();
    if modes.len() > 1 {
        fail("--check, --verify and --notes exclude each other");
    }
    if let Some(m) = modes.first()
        && (push || sign)
    {
        fail(&format!("--{m} creates no tag"));
    }

    let root = root();
    let version = check_versions(&root, version);
    if notes {
        println!("{}", changelog_notes(&root, &version).1);
        return;
    }
    if verify {
        let tags = tagged_versions(&root);
        if tags.last() == Some(&parse_version(&version)) {
            println!("{version} is already released: nothing to release, metadata consistent");
        } else {
            let found = released(&root, &version);
            if !found.is_empty() {
                fail(&format!("{} already exist for {version}", found.join(" and ")));
            }
            println!("Release {version} ready");
        }
        return;
    }
    check_tree(&root, !check);
    if check {
        check_build(&root, &version);
        println!("Build and lint passed");
        return;
    }

    let (tag, commit) = make_tag(&root, &version, sign);
    write_manifest(&root, &root.join("flathub"), &submission_manifest(&root, UPSTREAM, Some(&tag), &commit));
    println!("Submission files written to flathub/ ({tag} = {commit})");
    if push {
        run_cmd(&root, "git", &["push", "origin", &tag]);
    } else {
        println!("Push when ready: git push origin {tag}");
    }
}

fn git(root: &Path, args: &[&str]) -> String {
    output(root, "git", args)
}

fn parse_version(text: &str) -> Version {
    let parts: Vec<u32> = text.split('.').filter_map(|p| p.parse().ok()).collect();
    match (parts.as_slice(), text.split('.').count()) {
        ([a, b, c], 3) if text.chars().all(|c| c.is_ascii_digit() || c == '.') => (*a, *b, *c),
        _ => fail(&format!("'{text}' is not a MAJOR.MINOR.PATCH version")),
    }
}

fn show(v: Version) -> String {
    format!("{}.{}.{}", v.0, v.1, v.2)
}

fn is_version(text: &str) -> bool {
    let parts: Vec<&str> = text.split('.').collect();
    parts.len() == 3 && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

fn tagged_versions(root: &Path) -> Vec<Version> {
    let mut tags: Vec<Version> = git(root, &["tag", "--list", "v*"])
        .split_whitespace()
        .filter_map(|t| t.strip_prefix('v'))
        .filter(|t| is_version(t))
        .map(parse_version)
        .collect();
    tags.sort();
    tags
}

/// The body of the "## [VERSION] - DATE" section of CHANGELOG.md, and its date.
fn changelog_notes(root: &Path, version: &str) -> (String, String) {
    let path = root.join("CHANGELOG.md");
    if !path.exists() {
        fail("CHANGELOG.md is missing");
    }
    let text = read(&path);
    let heading = format!("## [{version}] - ");
    let lines: Vec<&str> = text.lines().collect();
    let Some(start) = lines.iter().position(|l| {
        l.strip_prefix(&heading)
            .is_some_and(|d| !d.trim().is_empty() && !d.trim().contains(char::is_whitespace))
    }) else {
        fail(&format!("CHANGELOG.md has no '## [{version}] - YYYY-MM-DD' section"));
    };
    let date = lines[start][heading.len()..].trim().to_string();
    let body: Vec<&str> = lines[start + 1..]
        .iter()
        .take_while(|l| !l.starts_with("## "))
        // Link definitions ("[0.1.0]: https://...") at the end of the file.
        .filter(|l| !is_link_definition(l))
        .copied()
        .collect();
    let body = body.join("\n").trim().to_string();
    if body.is_empty() {
        fail(&format!("the CHANGELOG.md section of {version} is empty"));
    }
    (date, body)
}

fn is_link_definition(line: &str) -> bool {
    let Some(rest) = line.strip_prefix('[') else { return false };
    let Some((label, target)) = rest.split_once("]:") else { return false };
    !label.is_empty() && !label.contains(']') && target.split_whitespace().count() == 1
}

/// A YYYY-MM-DD date, as a comparable number.
fn parse_date(text: &str) -> Option<u32> {
    let parts: Vec<&str> = text.split('-').collect();
    let ok = parts.len() == 3
        && parts.iter().zip([4, 2, 2]).all(|(p, n)| p.len() == n && p.chars().all(|c| c.is_ascii_digit()));
    if !ok {
        return None;
    }
    let (y, m, d): (u32, u32, u32) = (parts[0].parse().ok()?, parts[1].parse().ok()?, parts[2].parse().ok()?);
    ((1..=12).contains(&m) && (1..=31).contains(&d)).then_some(y * 10000 + m * 100 + d)
}

fn today(root: &Path) -> u32 {
    parse_date(&output(root, "date", &["+%F"])).unwrap_or_else(|| fail("cannot read today's date"))
}

/// Check every piece of release metadata; return the version.
fn check_versions(root: &Path, version: Option<String>) -> String {
    let cargo: toml::Table = read(&root.join("Cargo.toml"))
        .parse()
        .unwrap_or_else(|e| fail(&format!("Cargo.toml: {e}")));
    let cargo_version = cargo
        .get("package")
        .and_then(|p| p.get("version"))
        .and_then(|v| v.as_str())
        .unwrap_or_else(|| fail("Cargo.toml has no package version"))
        .to_string();
    let version = version.unwrap_or_else(|| cargo_version.clone());
    if version != cargo_version {
        fail(&format!("version {version} differs from Cargo.toml ({cargo_version})"));
    }
    let current = parse_version(&version);

    let name = format!("data/{APP_ID}.metainfo.xml.in");
    let xml = read(&root.join(&name));
    let doc = roxmltree::Document::parse(&xml).unwrap_or_else(|e| fail(&format!("{name}: {e}")));
    let releases: Vec<roxmltree::Node> = doc
        .root_element()
        .children()
        .filter(|n| n.has_tag_name("releases"))
        .flat_map(|r| r.children().filter(|n| n.has_tag_name("release")))
        .collect();
    let Some(release) = releases.first() else {
        fail(&format!("no <release> in {name}"));
    };
    let attr = |n: &roxmltree::Node, a: &str| n.attribute(a).unwrap_or_default().to_string();
    if attr(release, "version") != version {
        fail(&format!(
            "the first <release> of {name} is {}, not {version}: add a <release> for {version} first (newest first)",
            attr(release, "version")
        ));
    }
    let date_text = attr(release, "date");
    let Some(date) = parse_date(&date_text) else {
        fail(&format!("the <release> {version} of {name} has no valid date (YYYY-MM-DD): '{date_text}'"));
    };
    if date > today(root) {
        fail(&format!("the <release> {version} is dated {date_text}, in the future"));
    }
    let description: String = release
        .children()
        .find(|n| n.has_tag_name("description"))
        .map(|d| d.descendants().filter_map(|n| n.text()).collect())
        .unwrap_or_default();
    if description.trim().is_empty() {
        fail(&format!(
            "the <release> {version} of {name} has no <description>: write its release notes (shown by GNOME Software and Flathub)"
        ));
    }
    if let Some(previous) = releases.get(1) {
        let pv = attr(previous, "version");
        if parse_version(&pv) >= current {
            fail(&format!(
                "the <release> {version} is not newer than the one after it ({pv}): releases are listed newest first"
            ));
        }
        let pd = attr(previous, "date");
        if let Some(prev_date) = parse_date(&pd)
            && date < prev_date
        {
            fail(&format!(
                "the <release> {version} ({date_text}) is older than {pv} ({pd}): did you forget to update its date?"
            ));
        }
    }

    let (changelog_date, _) = changelog_notes(root, &version);
    if changelog_date != date_text {
        fail(&format!("CHANGELOG.md dates {version} {changelog_date}, the metainfo {date_text}"));
    }
    if let Some(latest) = tagged_versions(root).last()
        && current < *latest
    {
        fail(&format!("version {version} is older than the latest tag v{}", show(*latest)));
    }
    version
}

/// Whether a tag or a GitHub Release already exists for the version.
fn released(root: &Path, version: &str) -> Vec<String> {
    let tag = format!("v{version}");
    let mut found = Vec::new();
    if succeeds(root, "git", &["rev-parse", "-q", "--verify", &format!("refs/tags/{tag}")]) {
        found.push(format!("the tag {tag}"));
    }
    if succeeds(root, "gh", &["release", "view", &tag, "--json", "tagName"]) {
        found.push(format!("the GitHub Release {tag}"));
    }
    found
}

fn check_tree(root: &Path, require_main: bool) {
    if !git(root, &["status", "--porcelain", "--untracked-files=no"]).is_empty() {
        fail("the working tree has uncommitted changes (only committed files are built)");
    }
    let branch = git(root, &["branch", "--show-current"]);
    if require_main && branch != "main" {
        fail(&format!(
            "HEAD is on '{}', not on main",
            if branch.is_empty() { "a detached HEAD" } else { &branch }
        ));
    }
    output(root, "cargo", &["metadata", "--locked", "--format-version", "1"]);
    let (fresh, _) = crate::sources::generate();
    if fresh != read(&root.join("build-aux/cargo-sources.json")) {
        fail("build-aux/cargo-sources.json is out of date: run\n  cargo xtask cargo-sources\nand commit it");
    }
}

fn make_tag(root: &Path, version: &str, sign: bool) -> (String, String) {
    let tag = format!("v{version}");
    let found = released(root, version);
    if !found.is_empty() {
        fail(&format!(
            "{} already exist: bump the version in Cargo.toml, the metainfo and CHANGELOG.md for a new release",
            found.join(" and ")
        ));
    }
    let (_, notes) = changelog_notes(root, version);
    let message = format!("Baleine {version}\n\n{notes}");
    run_cmd(root, "git", &["tag", if sign { "-s" } else { "-a" }, &tag, "-m", &message]);
    println!("Tag {tag} created{}", if sign { " and signed" } else { "" });
    let commit = git(root, &["rev-parse", &format!("{tag}^{{commit}}")]);
    (tag, commit)
}

/// The manifest of build-aux/, its "dir" source replaced by a Git one.
fn submission_manifest(root: &Path, url: &str, tag: Option<&str>, commit: &str) -> Value {
    let path = format!("build-aux/{APP_ID}.json");
    let mut manifest: Value =
        serde_json::from_str(&read(&root.join(&path))).unwrap_or_else(|e| fail(&format!("{path}: {e}")));
    let module = manifest["modules"]
        .as_array_mut()
        .and_then(|ms| ms.iter_mut().find(|m| m.get("name").and_then(Value::as_str) == Some(MODULE)))
        .unwrap_or_else(|| fail(&format!("no module '{MODULE}' in {path}")));
    let mut sources: Vec<Value> = module["sources"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|s| s.get("type").and_then(Value::as_str) != Some("dir"))
        .collect();
    let mut git_source = json!({ "type": "git", "url": url });
    if let Some(tag) = tag {
        git_source["tag"] = json!(tag);
    }
    git_source["commit"] = json!(commit);
    sources.insert(0, git_source);
    module["sources"] = Value::Array(sources);
    manifest
}

fn write_manifest(root: &Path, dir: &Path, manifest: &Value) -> PathBuf {
    let path = dir.join(format!("{APP_ID}.json"));
    write(&path, &(serde_json::to_string_pretty(manifest).expect("JSON") + "\n"));
    write(&dir.join("cargo-sources.json"), &read(&root.join("build-aux/cargo-sources.json")));
    path
}

fn flatpak(cwd: &Path, command: Option<&str>, args: &[&str]) {
    let mut all = vec!["run"];
    let cmd;
    if let Some(c) = command {
        cmd = format!("--command={c}");
        all.push(&cmd);
    }
    all.push("org.flatpak.Builder");
    all.extend(args);
    run_cmd(cwd, "flatpak", &all);
}

fn check_build(root: &Path, version: &str) {
    let commit = git(root, &["rev-parse", "HEAD"]);
    let check_dir = root.join("flathub/.check");
    // Linted: the manifest as it will be submitted (the tag does not exist
    // yet, it is only checked by flatpak-builder, not by the linter).
    let manifest = write_manifest(
        root,
        &check_dir,
        &submission_manifest(root, UPSTREAM, Some(&format!("v{version}")), &commit),
    );
    // Built: the same manifest fetching HEAD from a bare clone of the local
    // repository, so nothing has to be pushed. A sandboxed build only accepts
    // local URLs inside the manifest directory, hence the clone.
    let clone = check_dir.join("baleine.git");
    let _ = std::fs::remove_dir_all(&clone);
    let clone_str = clone.display().to_string();
    run_cmd(root, "git", &["clone", "--bare", "--quiet", &root.display().to_string(), &clone_str]);
    let local = check_dir.join("local.json");
    let url = format!("file://{clone_str}");
    write(&local, &(serde_json::to_string_pretty(&submission_manifest(root, &url, None, &commit)).expect("JSON") + "\n"));

    // Like flathub-build: mirror the screenshots, and write full media URLs
    // in the catalogue (the default policy writes paths relative to
    // media_baseurl, which the linter rejects).
    let mirror = format!("--mirror-screenshots-url={FLATHUB_MEDIA}");
    flatpak(&check_dir, None, &["--force-clean", "--sandbox", "--user", "--install-deps-from=flathub",
        "--ccache", "--compose-url-policy=full", &mirror, "--state-dir=.flatpak-builder",
        "--repo=repo", "build-dir", "local.json"]);
    // Flathub serves the mirrored screenshots from this OSTree branch;
    // without it the repo lint reports appstream-screenshots-not-mirrored-in-ostree.
    let arch = output(root, "uname", &["-m"]);
    let branch = format!("--branch=screenshots/{arch}");
    flatpak(&check_dir, Some("ostree"), &["commit", "--repo=repo", "--canonical-permissions",
        &branch, "build-dir/files/share/app-info/media"]);
    println!("Built {commit} in flathub/.check/");

    // The expected warning is finish-args-flatpak-spawn-access (exception
    // requested in the PR); warnings do not fail the check.
    lint("manifest", &manifest.file_name().expect("name").to_string_lossy(), &check_dir);
    lint("repo", "repo", &check_dir);
}

fn lint(kind: &str, target: &str, cwd: &Path) {
    let out = Command::new("flatpak")
        .args(["run", "--command=flatpak-builder-lint", "org.flatpak.Builder", kind, target])
        .current_dir(cwd)
        .output()
        .unwrap_or_else(|e| fail(&format!("cannot run flatpak-builder-lint: {e}")));
    let stdout = String::from_utf8_lossy(&out.stdout);
    let report: Value = if stdout.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(&stdout).unwrap_or_else(|e| fail(&format!("flatpak-builder-lint {kind}: {e}")))
    };
    println!("flatpak-builder-lint {kind}:");
    if report.as_object().is_some_and(|o| !o.is_empty()) {
        println!("{}", serde_json::to_string_pretty(&report).expect("JSON"));
    } else {
        println!("  no errors, no warnings");
    }
    let errors = report.get("errors").and_then(Value::as_array).is_some_and(|e| !e.is_empty());
    if errors || !out.status.success() {
        fail(&format!("flatpak-builder-lint {kind} reported errors"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_and_dates() {
        assert_eq!(parse_version("1.12.3"), (1, 12, 3));
        assert!(is_version("0.1.0") && !is_version("0.1") && !is_version("0.1.x"));
        assert_eq!(parse_date("2026-12-16"), Some(20261216));
        assert_eq!(parse_date("2026-13-01"), None);
        assert_eq!(parse_date("26-12-01"), None);
        assert!(is_link_definition("[0.1.0]: https://example.org/x"));
        assert!(!is_link_definition("[0.1.0] - 2026-12-16"));
    }
}
