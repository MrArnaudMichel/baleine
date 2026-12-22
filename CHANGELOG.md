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
