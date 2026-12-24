# Contributing to Baleine

Thanks for your interest in Baleine! Bug reports, translations, ideas and code
are all welcome. Everyone taking part in the project follows the
[code of conduct](CODE_OF_CONDUCT.md).

## Reporting a bug or asking for a feature

Open an [issue](https://github.com/MrArnaudMichel/baleine/issues/new/choose)
and pick the matching form. For a bug, give the Baleine version (About
dialog), how it is installed (Flatpak, from source), the engine and its
version (Engine page) and, when possible, the output of the application run
from a terminal (`flatpak run fr.arnaudmichel.baleine`).

Security issues should not be reported in public: write to the address of the
maintainer's GitHub profile instead.

## Setting up

You need Rust (stable, edition 2024), GTK ≥ 4.18, libadwaita ≥ 1.8, gettext,
and a Docker or Podman engine. On Fedora:

```sh
sudo dnf install cargo gtk4-devel libadwaita-devel gettext
systemctl --user enable --now podman.socket   # or Docker
cargo run
```

`cargo run --features terminal` adds the VTE terminal if `vte-2.91-gtk4` is
installed. The Flatpak build is described in the [README](README.md#installing).

## Making a change

1. Fork the repository and branch from `dev`.
2. Keep the change focused: one feature or fix per pull request.
3. Before pushing, run:
   ```sh
   cargo fmt
   cargo clippy --all-targets -- -D warnings
   cargo test
   ```
   and, if you have a Podman engine, the integration tests (they create and
   delete `baleine-*` resources):
   ```sh
   DOCKER_HOST=unix://$XDG_RUNTIME_DIR/podman/podman.sock cargo test -- --ignored --test-threads=1
   ```
4. Open the pull request against `dev`. `main` only receives squash merges
   from `dev`, one per release or group of changes.

### Code

- The interface follows the [GNOME Human Interface Guidelines](https://developer.gnome.org/hig/).
  Use libadwaita widgets and symbolic icons available in the GNOME runtime or
  in `data/icons/` (only those exist inside the Flatpak).
- Every engine call goes through `src/api/` and runs on the Tokio runtime
  (`Ctx::spawn`, `Ctx::act`); never block the GTK thread.
- User-visible strings are wrapped in `gettext()` and written in English,
  in sentence case, without a final period in buttons and titles.

### Commits

Write commit messages in English, in the imperative mood, with a short
summary line ("Add volume backups") and, when useful, a body explaining why.

### Translations

See [Translations](README.md#translations) in the README: edit `po/<lang>.po`
with a PO editor (Gtranslator, Poedit, Lokalize) or by hand, then run
`cargo xtask po`.

### Changelog

Add a line under `[Unreleased]` in [CHANGELOG.md](CHANGELOG.md) for any change
a user would notice.

## Generative AI

Contributions made with the help of generative AI tools are accepted if you
say so in the pull request, naming the parts concerned, and if you have
reviewed, understood and tested all of them. You remain responsible for
everything you submit.

## Releasing (maintainer)

1. Rename `[Unreleased]` in CHANGELOG.md to `[X.Y.Z] - YYYY-MM-DD`.
2. Add the matching `<release>` with its notes at the top of the metainfo.
3. Bump the version in `Cargo.toml` and run `cargo update -p baleine`.
4. `cargo xtask release --verify`, then open the pull request to `main`. The
   Release guard workflow checks it again; after the squash merge the Release
   workflow tags the version and publishes the GitHub Release.
