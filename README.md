# Baleine 🐋

Baleine is a native GNOME application for managing the containers, images, volumes and
networks of a **Docker** or **Podman** engine running on your machine. It is written in Rust
with GTK 4 and libadwaita ([gtk4-rs](https://gtk-rs.org)) and is distributed as a Flatpak.

It covers what you would use Docker Desktop for, without the virtual machine: containers run
on the host kernel, and Baleine talks to the engine you already have (rootful or rootless
Docker, or Podman) through its API. No `docker` binary is needed.

![Containers, grouped by Compose project](data/screenshots/containers.png)

| Live logs | Resource charts |
|---|---|
| ![Logs](data/screenshots/d-logs.png) | ![Stats](data/screenshots/d-stats.png) |

## Features

**Containers**
- List, search, sort and filter containers. Compose projects are grouped: bring them up or
  down, pull, recreate, restart, and follow the merged logs of their services. Podman pods
  are shown with their containers.
- Start, stop, pause, restart, kill and delete, one at a time or in bulk.
- Run an image with a name, ports, volumes, environment, labels, command, restart policy,
  network, host name, user, working directory, health check, capabilities, CPU and memory
  limits, `--rm`, `-it` or privileged mode.
- Edit and recreate a container, export it as a `docker run` command or a Compose file,
  rename it, or turn it into an image (`commit`). Published ports open in the browser with
  one click.

**Container details**
- **Logs**: live, with ANSI colors, search (plain or regular expression), level filters,
  timestamps, line wrapping, copy and export.
- **Inspect**: a structured view (general, ports, mounts, networks, environment, labels), the
  raw JSON and the running processes.
- **Exec**: a real terminal (VTE) over the exec API, with resizing and a choice of shell.
- **Files**: browse, preview, edit, download and upload files and folders (drag and drop
  works), create folders, delete.
- **Stats**: CPU, memory, network and disk charts, live or over the last hour. An overview
  (`Ctrl+Shift+U`) sums up all containers.

**Images, builds and registries**
- List images with size and filters (in use, unused, dangling); inspect them and their layers.
- Pull, push and tag with per-layer progress; save and load `.tar` archives; clean up
  dangling or unused images.
- Build from a folder (Dockerfile, tag, build arguments, no cache, pull), with `.dockerignore`
  support, a live log, a persistent history, rebuilds and build cache cleanup.
- Search Docker Hub (official badge, stars), then pull a tag or run it directly.
- Images with a newer version in their registry are flagged and updated in one click.
- Scan an image for vulnerabilities with Trivy, run in a container, and export its software
  bill of materials (CycloneDX or SPDX).
- Log in to registries; the logins are kept in the keyring.

**Volumes, networks and engine**
- Volumes with their size and users: create, browse, back up, restore, clone, delete, prune.
- Networks (bridge, macvlan, ipvlan, subnet, gateway, internal): create them and connect or
  disconnect containers.
- Engine information, start and stop, reconnect, disk usage by category, clean-up and purge.
- Switch between `docker context` contexts, or connect to a remote engine over TLS or SSH.
- Secrets and Swarm configs.
- Select and delete several images, volumes or networks at once.

**Everyday use**
- Notifications when a container crashes, runs out of memory or fails its healthcheck, or
  when a long task ends, while the window is in the background. They lead to the logs or
  restart the container.
- Search everything with `Ctrl+K`; a [user guide](docs/user-guide.md) opens with `F1`.
- A welcome dialog on first launch, and a layout that fits phones.
- Preferences for the theme, confirmations, notifications, logs, the connection (automatic,
  context or address) and the engine commands.
- Keyboard shortcuts (`Ctrl+?`).
- Available in English, French, Spanish, German and Simplified Chinese.

Baleine deliberately leaves out Docker Desktop's VM, Kubernetes, extensions, Scout and Docker
account features.

## Installing

Build and install the Flatpak for the current user:

```sh
build-aux/build-flatpak.sh
flatpak run fr.arnaudmichel.baleine
```

The script installs the runtime and SDK from Flathub (`org.gnome.Platform//51`,
`org.gnome.Sdk//51`, `org.freedesktop.Sdk.Extension.rust-stable//26.08`), builds the
application, installs it and writes a `baleine.flatpak` bundle that you can install on
another machine with `flatpak install --user baleine.flatpak`. The release build uses LTO and
a lot of memory: on a modest machine, limit it with `JOBS=2 build-aux/build-flatpak.sh`.

To build by hand instead:

```sh
flatpak-builder --user --install --force-clean build-dir build-aux/fr.arnaudmichel.baleine.json
```

The build runs offline, as Flathub requires: the crates are listed in
`build-aux/cargo-sources.json`. Regenerate it whenever `Cargo.lock` changes:

```sh
cargo xtask cargo-sources
```

The manifest also builds **VTE 0.84** for GTK 4, which the GNOME runtime does not include,
for the terminal.

### Sandbox permissions

| Permission | Why |
|---|---|
| `--filesystem=/run/docker.sock` | System Docker |
| `--filesystem=xdg-run/docker.sock` | Rootless Docker |
| `--filesystem=xdg-run/podman`, `/run/podman` | Rootless and system Podman |
| `--filesystem=~/.docker:ro` | Docker contexts and registry credentials |
| `--filesystem=home:ro` | Real host paths for build contexts and mounted volumes |
| `--share=network` | Remote engines (`tcp://`), Docker Hub and registries |
| `--talk-name=org.freedesktop.Flatpak` | Start and stop the engine on the host (`flatpak-spawn --host`) |

Vulnerability scans run Trivy in a container that receives the engine socket, as Trivy
needs it to read the image. Registry logins go to the keyring through the Secret portal,
which needs no permission.

## Troubleshooting

**"Permission Needed", or `Permission denied (os error 13)` on `/var/run/docker.sock`**

Docker runs as root and your account is not in the `docker` group; the `docker` command
would fail in the same way. Click **Allow Access** and enter your password: Baleine adds your
account to the socket's group, which takes effect at your next session, and sets an ACL on
the socket so that it connects right away. Nothing needs restarting.

Keep in mind that the `docker` group is equivalent to root access. To avoid it, choose
**Use Podman Instead**, which enables `podman.socket` without root. By hand:

```sh
sudo usermod -aG docker $USER                    # then log out and back in
systemctl --user enable --now podman.socket      # or use rootless Podman
```

In automatic mode, Baleine tries every known socket: if Docker denies access but Podman
answers, it connects to Podman.

## Development

```sh
cargo run                       # host build, with a simple console instead of VTE
cargo run --features terminal   # with VTE, if vte-2.91-gtk4 is installed on the host
cargo test                      # unit tests
# integration tests against a real engine (creates and deletes "baleine-*" resources)
DOCKER_HOST=unix://$XDG_RUNTIME_DIR/podman/podman.sock cargo test -- --ignored --test-threads=1
```

To try another language: `LANGUAGE=de cargo run`.

Maintenance commands live in `build-aux/xtask`, a small Rust tool outside the application
(its dependencies never reach the Flatpak build): `cargo xtask po` (translations),
`cargo xtask cargo-sources` (offline Flatpak sources) and `cargo xtask release` (release
checks and tag). `cargo xtask help` lists them.

### Architecture

```
src/
├── main.rs           gettext, resources, startup
├── application.rs    AdwApplication, actions, About, shortcuts
├── runtime.rs        bridge between Tokio and the GLib main loop
├── engine.rs         socket discovery, contexts, connection, host commands
├── api/              engine operations (bollard), turned into simple models for the UI:
│                     containers, stats, exec, files, images, run, volumes, networks, build,
│                     system, compose, pods, registry, scan, secrets
├── config.rs         preferences in GSettings (JSON file when the schema is missing)
├── format.rs         sizes, relative dates, ANSI parser
├── debug.rs          scripted screenshots
└── ui/
    ├── window.rs           sidebar, engine state, events, notifications, breakpoints
    ├── containers.rs       list, Compose projects and pods, multiple selection
    ├── container_details.rs + logs.rs, terminal.rs, files.rs, stats.rs, history.rs
    ├── images.rs, image_details.rs, run_dialog.rs, scan.rs, dialogs.rs
    ├── volumes.rs, networks.rs, builds.rs, hub.rs, compose.rs, engine_page.rs, secrets.rs
    ├── palette.rs (Ctrl+K), selection.rs, tasks.rs, welcome.rs, registries.rs
    └── preferences.rs, widgets.rs, mod.rs (shared Ctx, layout level)
```

Engine calls run on a dedicated Tokio runtime. Their results come back to the GTK thread
through channels and are consumed with `glib::spawn_future_local`. Streams (logs, stats,
events, exec, pull, build) stop on their own when the page that shows them goes away, since
its receiver is dropped. Engine events trigger a debounced refresh of the visible pages, so
the interface stays in sync with changes made from the command line.

### Translations

English is the source language; the translations are French (`fr`), Spanish (`es`), German
(`de`) and Simplified Chinese (`zh_CN`), in `po/<lang>.po`. Edit them with a PO editor
(Gtranslator, Poedit, Lokalize) or by hand, then run:

```sh
cargo xtask po
```

It extracts the strings from the Rust code (`gettext`, `ngettext`), `data/*.desktop.in` and
`data/*.metainfo.xml.in` into `po/baleine.pot`, merges them into every `po/<lang>.po`, lists
the strings left to translate, and rejects any translation that drops a placeholder (`{}`,
`{name}`…) or lacks a plural form. To add a language:

```sh
msginit -i po/baleine.pot -l <lang> -o po/<lang>.po --no-translator
echo <lang> >> po/LINGUAS
```

The desktop entry and the AppStream metadata only contain English; `msgfmt --desktop` and
`msgfmt --xml` merge the translations from the `.po` files into them at install time. To
check the result:

```sh
msgfmt --desktop --template data/fr.arnaudmichel.baleine.desktop.in -d po -o /tmp/baleine.desktop
msgfmt --xml --template data/fr.arnaudmichel.baleine.metainfo.xml.in -d po -o /tmp/baleine.metainfo.xml
desktop-file-validate /tmp/baleine.desktop
appstreamcli validate --pedantic /tmp/baleine.metainfo.xml
```

### Scripted screenshots

A capture mode, enabled only through environment variables, drives the interface and saves
screenshots. It also works headless with the Broadway backend:

```sh
gtk4-broadwayd :5 &
GDK_BACKEND=broadway BROADWAY_DISPLAY=:5 BALEINE_SHOT_DIR=/tmp/shots \
BALEINE_SHOTS="wait:2000;shot:containers;section:1;wait:1500;shot:images;quit" cargo run
```

Commands: `wait:<ms>`, `section:<n>`, `action:<name>`, `actionv:<name>=<value>`,
`row[:title]`, `rowaction:<row title>|<action>`, `expand:<title>`, `click:<label or tooltip>`,
`tab:<name>`, `type:<text>`, `scroll:<px>`, `back`, `size:<w>x<h>`, `dialog`,
`measure:<px>` (widgets wider than that), `shot:<name>`, `quit`.

## Links

- Project page: <https://arnaudmichel.fr/projects/baleine>
- Code and issues: <https://github.com/MrArnaudMichel/baleine>
- User guide: [docs/user-guide.md](docs/user-guide.md)
- Contributing: [CONTRIBUTING.md](CONTRIBUTING.md). Baleine follows the
  [GNOME Code of Conduct](https://conduct.gnome.org/), see [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).
- Application ID: `fr.arnaudmichel.baleine`

## License

Baleine is free software, released under the GNU General Public License, version 3 or (at
your option) any later version. See [COPYING](COPYING).

Docker is a trademark of Docker, Inc. Baleine is not affiliated with Docker, Inc.
