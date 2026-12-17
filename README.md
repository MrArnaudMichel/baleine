# Baleine 🐋

**Baleine** is a native GNOME application (GTK 4 + libadwaita, written in Rust with
[gtk4-rs](https://gtk-rs.org)) that brings the features of **Docker Desktop** to Linux,
distributed as a **Flatpak**. It drives a **Docker** (rootful or rootless) or **Podman** engine
already installed on the machine, through its API: no virtual machine, no `docker` binary
required.

![Containers](data/screenshots/containers.png)

## Features

| Docker Desktop | Baleine |
|---|---|
| Container list, "running only" filter, search | Yes, plus grouping of **Compose** projects (start/stop/restart/delete the whole project) |
| Start / Stop / Pause / Restart / Kill / Delete | Yes, one at a time or **in bulk** (selection mode) |
| Container CPU / memory cards | Yes, plus aggregated usage in the sidebar footer |
| Clickable ports (open in the browser) | Yes |
| Container details: **Logs** | Live, ANSI colors, search with highlighting, timestamps, line wrapping, copy, export |
| Details: **Inspect** | Structured view (general, ports, mounts, networks, env, labels), raw JSON and processes (`top`) |
| Details: **Exec** (terminal) | A real **VTE** terminal over the exec API (TTY, resizing), shell selection |
| Details: **Files** | Browse, preview, save, upload a file, new folder, delete |
| Details: **Stats** | Live CPU, memory, network and disk charts |
| Rename, create an image from a container (`commit`) | Yes |
| Images: list, filters (in use / unused / dangling), size | Yes |
| Run with options (name, ports, volumes, env) | Yes, plus command, restart policy, network, CPU/RAM limits, `--rm`, `-it`, privileged |
| Pull / Push / Tag / Inspect / layers (history) | Yes, with per-layer progress |
| Save / Load images (`.tar`) | Yes |
| Image cleanup | Dangling images or all unused ones |
| Volumes: list, size, users, create, delete, prune | Yes |
| Networks | Create (bridge/macvlan/ipvlan, subnet, gateway, internal), connect/disconnect containers |
| **Builds** | Build from a folder (Dockerfile, tag, build args, no-cache, pull), `.dockerignore`, live log, persistent history, rebuild, cache cleanup |
| **Docker Hub** search | Official badge, stars, pull a tag, run directly |
| Engine: status, start / stop, "Troubleshoot" | Engine info, start/stop through the host, reconnect, disk usage by category, **Clean / Purge data** |
| Docker contexts | Switch between `docker context` contexts |
| Notifications | Crash (non-zero exit code), OOM, failing healthcheck (when the window is not focused) |
| Preferences | Theme, confirmations, notifications, logs, connection (auto / context / address), engine commands |
| Keyboard shortcuts | Yes (`Ctrl+?`) |
| Translations | English, **French**, **Spanish**, **German**, **Simplified Chinese**: interface, desktop entry and AppStream data |

What Baleine deliberately does not do: Docker Desktop's VM (useless on Linux, containers run
on the host kernel), Kubernetes, Extensions, Scout and the Docker account features.

## Installing the Flatpak

```sh
# All in one: installs the runtime/SDK from Flathub, builds, installs
# for the current user and writes the baleine.flatpak bundle
build-aux/build-flatpak.sh
flatpak run fr.arnaudmichel.baleine

# Install the bundle on another machine
flatpak install --user baleine.flatpak
```

Or by hand:

```sh
flatpak-builder --user --install --force-clean build-dir build-aux/fr.arnaudmichel.baleine.json
```

Requirements: `org.gnome.Platform//51`, `org.gnome.Sdk//51` and
`org.freedesktop.Sdk.Extension.rust-stable//26.08`, from Flathub. The release build (LTO)
uses a lot of RAM: limit it with `JOBS=2 build-aux/build-flatpak.sh` on a modest machine.

The build is **offline** (Flathub compatible): the crates are listed in
`build-aux/cargo-sources.json`. Regenerate it after any change to `Cargo.lock`:

```sh
python3 build-aux/generate-cargo-sources.py Cargo.lock build-aux/cargo-sources.json
```

The manifest bundles **VTE 0.84** (GTK 4), which the GNOME runtime lacks, for the terminal.

### Sandbox permissions

| Permission | Why |
|---|---|
| `--filesystem=/run/docker.sock` | System Docker |
| `--filesystem=xdg-run/docker.sock` | Rootless Docker |
| `--filesystem=xdg-run/podman`, `/run/podman` | Rootless / system Podman |
| `--filesystem=~/.docker:ro` | Docker contexts and registry credentials (`auths`) |
| `--filesystem=home:ro` | Real paths for build contexts and mounted volumes |
| `--share=network` | Remote engines (`tcp://`) |
| `--talk-name=org.freedesktop.Flatpak` | Start/stop the engine on the host (`flatpak-spawn --host`) |

> For system Docker, your user must be able to access the socket (`docker` group), just like
> with the CLI.

## Development

```sh
cargo run                       # host build (fallback console instead of VTE)
cargo run --features terminal   # with VTE, if vte-2.91-gtk4 is installed on the host
cargo test                      # unit tests
# integration tests against a real engine (creates/deletes "baleine-*" resources)
DOCKER_HOST=unix://$XDG_RUNTIME_DIR/podman/podman.sock cargo test -- --ignored --test-threads=1
```

### Translations

Languages: English (source language), French (`fr`), Spanish (`es`), German (`de`) and
Simplified Chinese (`zh_CN`). Translations are written in
`build-aux/translations/<lang>.py` (an `English msgid → translation` dictionary and the
`Plural-Forms` rule), then:

```sh
python3 build-aux/update-po.py
```

extracts the strings from the Rust code, `data/*.desktop.in` and `data/*.metainfo.xml.in`,
regenerates `po/baleine.pot`, `po/<lang>.po` and `po/LINGUAS`, lists missing or obsolete
strings and rejects a translation that drops a parameter (`{}`, `{name}`…). To add a
language, create a new file in `build-aux/translations/`.

The desktop entry and the AppStream data contain English only: at install time,
`msgfmt --desktop` and `msgfmt --xml` merge the translations from the `.po` files into them.
To check them locally:

```sh
msgfmt --desktop --template data/fr.arnaudmichel.baleine.desktop.in -d po -o /tmp/baleine.desktop
msgfmt --xml --template data/fr.arnaudmichel.baleine.metainfo.xml.in -d po -o /tmp/baleine.metainfo.xml
desktop-file-validate /tmp/baleine.desktop
appstreamcli validate --pedantic /tmp/baleine.metainfo.xml
```

To run the application in another language: `LANGUAGE=de cargo run`.

### Automated screenshots

The application has a scripted capture mode (enabled only by an environment variable),
handy in CI or headless with the Broadway backend:

```sh
gtk4-broadwayd :5 &
GDK_BACKEND=broadway BROADWAY_DISPLAY=:5 BALEINE_SHOT_DIR=/tmp/shots \
BALEINE_SHOTS="wait:2000;shot:containers;section:1;wait:1500;shot:images;quit" cargo run
```

Commands: `wait:<ms>`, `section:<n>`, `action:<name>`, `row[:title]`, `tab:<name>`, `type:<text>`,
`back`, `size:<w>x<h>`, `shot:<name>`, `quit`.

### Architecture

```
src/
├── main.rs           gettext, resources, startup
├── application.rs    AdwApplication, actions, About, shortcuts
├── runtime.rs        Tokio ⇄ GLib main loop bridge (oneshot / async-channel)
├── engine.rs         socket discovery, contexts, connection, host commands
├── api.rs            Docker operations (bollard) → simple models for the UI
├── config.rs         persistent JSON preferences
├── format.rs         sizes, relative dates, ANSI parser
├── debug.rs          scripted screenshots
└── ui/
    ├── window.rs           sidebar, engine state, events, notifications
    ├── containers.rs       list, Compose, multiple selection
    ├── container_details.rs + logs.rs, terminal.rs, files.rs, stats.rs
    ├── images.rs, image_details.rs, run_dialog.rs, dialogs.rs
    ├── volumes.rs, networks.rs, builds.rs, hub.rs, engine_page.rs
    └── preferences.rs, widgets.rs, mod.rs (shared Ctx)
```

Engine calls run on a dedicated **Tokio** runtime; results come back to the GTK thread through
channels and are consumed with `glib::spawn_future_local`. Streams (logs, stats, events, exec,
pull, build) stop by themselves when the page showing them goes away (the receiver is
dropped). The engine event stream triggers a (debounced) refresh of the visible pages, so the
interface stays in sync with the CLI.

## Troubleshooting

**"Permission Needed" / `Permission denied (os error 13)` on `/var/run/docker.sock`**:
Docker runs as root and your account is not in the `docker` group (the `docker` CLI would fail
the same way). Click **Allow Access**: after your password (polkit), Baleine adds your account
to the socket's group (permanent, effective at your next session) and sets an ACL on the
socket (effective immediately), then connects. Nothing to restart. The `docker` group grants
root-equivalent rights; to avoid it, choose **Use Podman Instead** (enables `podman.socket`
without root). By hand:

```sh
sudo usermod -aG docker $USER                    # then log out and back in
systemctl --user enable --now podman.socket      # or rootless Podman
```

In automatic mode, Baleine tries every known socket: if Docker denies access but Podman
answers, it connects to Podman.

## Design decisions and known limitations

- **Application ID**: `fr.arnaudmichel.baleine`, on the `arnaudmichel.fr` domain (project site:
  <https://arnaudmichel.fr/projects/baleine>, code and issues: <https://github.com/MrArnaudMichel/baleine>).
- **No VM**, so no global "Resources" settings: CPU/RAM limits are set per container at
  launch.
- **Compose**: projects started with `docker compose` / `podman compose` are recognized and
  can be controlled (start/stop/restart/delete), but Baleine does not run `compose up` itself.
- **Terminal**: VTE is not in the GNOME runtime, so it is built into the Flatpak. Outside the
  Flatpak, without the `terminal` feature, a simplified console (TextView) replaces it.
- **Starting/stopping the engine** goes through `flatpak-spawn --host` (user systemd, or
  `pkexec systemctl` for system Docker); the commands can be customized in the preferences.
- Tested against **Podman 6.2** (Docker-compatible API); access to the system Docker socket
  from the sandbox (`/run/docker.sock`) could not be tested on the development machine.

## License

GPL-3.0-or-later. Docker is a trademark of Docker, Inc.; Baleine is not affiliated with
Docker, Inc.
