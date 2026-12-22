# Changelog

All notable changes to Baleine are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

Each released section must match the `<release>` of the same version in
`data/fr.arnaudmichel.baleine.metainfo.xml.in` (same date, same notes, shorter
there): `build-aux/release.py --verify` checks it, and its text becomes the
message of the release tag and the notes of the GitHub Release.

To release, rename `[Unreleased]` to `[X.Y.Z] - YYYY-MM-DD`, add the matching
`<release>` to the metainfo and bump the version in `Cargo.toml`.

## [Unreleased]

### Added

- Compose projects: up, down, pull, recreate and restart them, with the merged
  logs of all their services.
- Podman pods: list them with their containers; start, stop, restart or
  delete them.
- Remote engines over TLS and SSH, and logins to registries, kept in the
  keyring.
- Edit and recreate a container, or export it as a `docker run` command or a
  Compose file. The run dialog gains host name, user, working directory,
  health check, capabilities and labels.
- Images that have a newer version in their registry are flagged and can be
  updated in one click.
- Files: upload folders and dropped files, download folders, edit text files
  in place.
- Volumes: browse, back up, restore and clone them.
- Logs: filter by pattern (plain or regular expression) and by level.
- An hour of resource usage history, per container and for all containers.
- Vulnerability scans with Trivy and software bills of materials (CycloneDX,
  SPDX).
- Secrets and Swarm configs.
- Select and delete several images, volumes or networks at once.
- Search everything with `Ctrl+K`, a user guide on `F1`, and more shortcuts.
- A welcome dialog on first launch.
- Notifications offer Show Logs and Restart; long tasks that end in the
  background send one too.
- Copy buttons for IDs, digests, IP addresses and port addresses.

### Changed

- Preferences are stored in GSettings.
- Long operations are listed in one place and can be cancelled.
- The container and image lists can be sorted, and are rebuilt only when they
  change.
- The window fits phones (360 px wide).
- Empty lists and errors offer a way out: clear the filters, try again or
  start the container.
- Icon-only buttons and status dots are named for screen readers.
- Counts use the plural rules of each language.

### Fixed

- Podman containers that never ran no longer show “292 years ago”.

## [0.1.0] - 2026-12-16

First release.

### Added

- Containers: start, stop, pause, restart, rename and delete them, one at a
  time or in bulk, with Compose projects grouped together.
- Container details: live logs with colors and search, an interactive
  terminal, a file browser, resource charts, processes and the raw inspect
  output.
- Run dialog with ports, volumes, environment variables and resource limits.
- Images: pull, push, tag, save, load, build (with a history) and inspect
  them; Docker Hub search.
- Volumes, networks, engine information, disk usage and clean-up.
- Docker contexts, rootless Docker and Podman support; starting and stopping
  the engine from the sandbox.
- Translations: French, German, Spanish and Simplified Chinese.

[Unreleased]: https://github.com/MrArnaudMichel/baleine/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/MrArnaudMichel/baleine/releases/tag/v0.1.0
