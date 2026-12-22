# Baleine user guide

Baleine manages the containers, images, volumes and networks of a Docker or Podman engine.
This guide covers connecting to an engine, the everyday tasks, and what to do when something
does not work. Press `F1` in Baleine to open it, and `Ctrl+?` for the keyboard shortcuts.

- [Connecting to an engine](#connecting-to-an-engine)
- [Containers](#containers)
- [Compose projects and pods](#compose-projects-and-pods)
- [Images and registries](#images-and-registries)
- [Volumes](#volumes)
- [Secrets](#secrets)
- [Resource usage](#resource-usage)
- [Searching and the keyboard](#searching-and-the-keyboard)
- [Privacy and data](#privacy-and-data)
- [Troubleshooting](#troubleshooting)

## Connecting to an engine

By default Baleine connects **automatically**: it tries `DOCKER_HOST`, the current
`docker context`, then the usual sockets of rootless Docker, Podman and system Docker, and uses
the first that answers. The footer of the sidebar shows the engine in use; the button next to
it switches between engines and contexts.

To pick one yourself, open **Preferences → Engine**:

| Connection | Address | Notes |
|---|---|---|
| Local socket | `unix:///run/user/1000/podman/podman.sock` | Rootless Podman. Enable it with `systemctl --user enable --now podman.socket`. |
| Local socket | `unix:///var/run/docker.sock` | System Docker. Your account needs access to the socket (see [Troubleshooting](#troubleshooting)). |
| SSH | `ssh://user@server` | Uses your SSH agent and keys. The remote user needs access to the Docker socket. |
| TLS | `tcp://server:2376` or `https://server:2376` | Certificates are read from the directory set in the preferences, the context, `DOCKER_CERT_PATH` or `~/.docker`: `ca.pem`, `cert.pem` and `key.pem`. |
| Context | any `docker context` | Contexts made with `docker context create` are listed on the **Engine** page. |

Unencrypted `tcp://` without TLS gives anyone on the network root access to the server: only
use it on a trusted, local network.

**Start and stop.** When the engine is not running, Baleine offers to start it. The commands it
runs on the host can be changed in **Preferences → Engine**.

## Containers

**Run a container** (`Ctrl+N`): choose an image, a name, ports, volumes, environment variables
and labels. **Advanced** holds the command, restart policy, network, host name, user, working
directory and resource limits; **Health Check** and **Security** (capabilities, privileged
mode) follow. The `⋮` menu copies the settings as a `docker run` command or a Compose file.

**Edit a container.** A container cannot be changed once created. **Edit and Recreate…** in its
menu opens the same dialog with its settings; **Recreate** replaces it. The old container is
kept, renamed, until the new one runs, and is put back if anything fails. Data written inside
the container (outside volumes) is lost, as with `docker rm` followed by `docker run`.

**Export.** Each container can be copied as a `docker run` command or saved as a Compose file.
Values that come from the image are left out, so the result stays short.

**Container page.** Click a container to see:

- **Logs**, live. The search field highlights matches; the filter menu shows only the lines
  that match (as text, or as a regular expression) or only warnings and errors. Lines that the
  program did not color get the color of their level. Copy and save use the lines shown.
- **Inspect**: settings, ports, mounts, networks, environment, labels, the raw JSON and the
  processes.
- **Exec**: a terminal inside the container.
- **Files**: browse and preview files, upload files or folders (or drop them on the list),
  download a folder, edit a text file in place, create folders, delete.
- **Stats**: live CPU, memory, network and disk charts, or the last 5 minutes, 15 minutes or
  hour.

## Compose projects and pods

Containers created by Docker Compose are grouped by project. **Open Compose File…** (`Ctrl+O`)
opens a project from its `compose.yaml`; from the containers list, the arrow of a project row opens it too. The
project page runs **Up** and **Down**, pulls, rebuilds, restarts or stops it, shows the command
output and the Compose file, and shows the logs of all its services together (the
document button), each line prefixed with its service.

Baleine runs the Compose command of the host (`docker compose`, `docker-compose`, `podman
compose` or `podman-compose`, the first installed), pointed at the engine it is connected to.

With Podman, the containers of a pod are grouped under it, and the pod can be started,
stopped, restarted or deleted as a whole.

## Images and registries

**Pull** (`Ctrl+P`), push, tag, save and load images. An **Update** badge appears on images
whose tag points to a newer version in its registry; click it to pull the new version. The
check runs every six hours and can be turned off in the preferences.

**Registries.** Log in to private registries in **Preferences → Registries**. Passwords are kept
in the GNOME keyring. Credentials already saved by `docker login` or `podman login` are used
too.

**Vulnerabilities.** **Scan for Vulnerabilities** in the menu of an image lists the known
vulnerabilities of its packages by severity, with the version that fixes them. **Export
Software Bill of Materials…** saves the list of its packages as CycloneDX or SPDX. Both use
[Trivy](https://trivy.dev), run in a container: its image (about 200 MB) and its database are
downloaded the first time, and the database is kept in the `baleine-trivy-cache` volume. The
Trivy container is given the engine socket to read the image.

## Volumes

Volumes are only reachable through containers. For the actions below, Baleine starts a small
`busybox` container with the volume mounted, without network, and removes it when done.

- **Browse Files**: the file browser, on the volume.
- **Back Up…**: save the content to a `.tar` archive.
- **Restore From Backup…**: extract an archive into the volume. Files with the same name are
  replaced; other files are kept.
- **Clone…**: create a new volume with a copy of the files.

Stop the containers that write to a volume before backing it up, so that the copy is
consistent.

## Secrets

The **Engine** page lists secrets: passwords and keys given to containers as files. Podman
keeps them without anything else; Docker needs Swarm mode (`docker swarm init`). Swarm managers
also have **configs**, configuration files shared with services. The value of a secret cannot
be read back once created.

## Resource usage

The summary at the bottom of the sidebar, or `Ctrl+Shift+U`, opens **Resource Usage**: total
CPU, memory, network and disk use over the last 5 minutes, 15 minutes or hour, and the
containers using the most. Samples are taken every few seconds while Baleine is open, and kept
for an hour.

## Searching and the keyboard

`Ctrl+K` searches everything: containers, images, volumes, networks, sections and commands.
`Ctrl+F` searches the current page. Lists have a selection mode (the check mark button, or
`Ctrl+A`) to delete several items at once. `Ctrl+?` lists every shortcut.

## Privacy and data

Baleine talks only to your container engine and, when you use them, to registries and Docker
Hub (searches, pulls, update checks, logins) and to Trivy's database mirrors (scans). It has no
telemetry. Settings are stored with GSettings; build history and recent searches in
`~/.var/app/fr.arnaudmichel.baleine/config/baleine/state.json` (Flatpak).

## Troubleshooting

**"Permission Needed", or `Permission denied` on `/var/run/docker.sock`.** System Docker runs as
root, and only `root` and the `docker` group can use its socket. **Allow Access** adds your
account to the group (for your next session) and grants access to the socket right away. The
`docker` group is equivalent to root access: rootless Podman (**Use Podman Instead**) avoids it.

**No engine found.** Start one: `systemctl --user enable --now podman.socket` for Podman, or
`sudo systemctl enable --now docker` for Docker. For a remote engine, check that `docker -H
<address> info` works from a terminal.

**SSH connections fail.** Baleine uses your SSH agent: check that `ssh-add -l` lists your key
and that `ssh user@server docker info` works without a password prompt.

**Compose actions fail with "no compose command".** Install the Compose plugin
(`docker-compose-plugin`) or `podman-compose` on the host.

**A scan fails.** Trivy needs network access to download its database, and the engine must be
able to pull `docker.io/aquasec/trivy`. With SELinux, the Trivy container is started with
labels disabled so that it can use the socket.

**Something else.** Report it on the
[issue tracker](https://github.com/MrArnaudMichel/baleine/issues), with the Baleine version
(**About Baleine**), the engine and its version (**Engine** page), and what you did.
