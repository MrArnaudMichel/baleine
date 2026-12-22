//! Engine connection management: socket discovery, Docker CLI contexts, the
//! shared client, and host commands to start/stop the engine from the sandbox.

use anyhow::{Context as _, Result, anyhow};
use bollard::Docker;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

static CLIENT: RwLock<Option<Docker>> = RwLock::new(None);
/// Address of the connected engine (as given to `client_for_host`).
static HOST: RwLock<Option<String>> = RwLock::new(None);

/// The Unix socket of the connected engine, if it is reached through one.
pub fn current_socket() -> Option<PathBuf> {
    let host = HOST.read().unwrap_or_else(|e| e.into_inner()).clone()?;
    if let Some(p) = host.strip_prefix("unix://") {
        Some(PathBuf::from(p))
    } else if host.starts_with('/') {
        Some(PathBuf::from(host))
    } else {
        None
    }
}

/// The shared engine client. Fails if the engine is not connected.
pub fn docker() -> Result<Docker> {
    CLIENT
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .ok_or_else(|| anyhow!("The container engine is not connected"))
}

pub fn disconnect() {
    *CLIENT.write().unwrap_or_else(|e| e.into_inner()) = None;
    *HOST.write().unwrap_or_else(|e| e.into_inner()) = None;
}

#[derive(Debug, Clone, Default)]
pub struct EngineInfo {
    pub host: String,
    pub product: String,
    pub version: String,
    pub api_version: String,
    pub os: String,
    pub kernel: String,
    pub arch: String,
    pub name: String,
    pub ncpu: i64,
    pub mem_total: i64,
    pub storage_driver: String,
    pub root_dir: String,
    pub cgroup: String,
    pub containers: i64,
    pub running: i64,
    pub paused: i64,
    pub stopped: i64,
    #[allow(dead_code)]
    pub images: i64,
    pub rootless: bool,
}

impl EngineInfo {
    pub fn is_podman(&self) -> bool {
        self.product.to_lowercase().contains("podman")
    }
}

/// How the user asked us to connect, snapshotted from the settings.
#[derive(Debug, Clone)]
pub struct ConnectionRequest {
    pub mode: String,
    pub context: String,
    pub host: String,
}

impl ConnectionRequest {
    pub fn from_settings() -> Self {
        let s = crate::config::get();
        Self {
            mode: s.connection,
            context: s.context,
            host: s.host,
        }
    }
}

pub fn in_flatpak() -> bool {
    Path::new("/.flatpak-info").exists()
}

fn runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            use std::os::unix::fs::MetadataExt;
            let uid = std::fs::metadata("/proc/self")
                .map(|m| m.uid())
                .unwrap_or(1000);
            PathBuf::from(format!("/run/user/{uid}"))
        })
}

/// Unix sockets probed in automatic mode, in order of preference.
pub fn candidate_sockets() -> Vec<(String, PathBuf)> {
    let rt = runtime_dir();
    let mut v = vec![
        ("Docker".to_string(), PathBuf::from("/run/docker.sock")),
        ("Docker".to_string(), PathBuf::from("/var/run/docker.sock")),
        ("Docker (rootless)".to_string(), rt.join("docker.sock")),
        (
            "Podman (rootless)".to_string(),
            rt.join("podman/podman.sock"),
        ),
        (
            "Podman".to_string(),
            PathBuf::from("/run/podman/podman.sock"),
        ),
    ];
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        // Docker Desktop for Linux / colima / rancher-desktop style sockets.
        v.push((
            "Docker Desktop".into(),
            home.join(".docker/desktop/docker.sock"),
        ));
        v.push(("Colima".into(), home.join(".colima/default/docker.sock")));
        v.push(("Rancher Desktop".into(), home.join(".rd/docker.sock")));
    }
    v
}

pub fn existing_sockets() -> Vec<(String, PathBuf)> {
    candidate_sockets()
        .into_iter()
        .filter(|(_, p)| p.exists())
        .collect()
}

#[derive(Debug, Clone)]
pub struct DockerContext {
    pub name: String,
    pub host: String,
    /// ca.pem, cert.pem and key.pem of a TLS context.
    pub tls_dir: Option<PathBuf>,
    pub description: String,
    pub current: bool,
}

fn docker_config_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("DOCKER_CONFIG") {
        return Some(PathBuf::from(d));
    }
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".docker"))
}

/// Contexts defined with `docker context create`, plus the implicit "default".
pub fn list_contexts() -> Vec<DockerContext> {
    let mut out = Vec::new();
    let Some(cfg) = docker_config_dir() else {
        return out;
    };
    let current = std::fs::read_to_string(cfg.join("config.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| {
            v.get("currentContext")
                .and_then(|c| c.as_str())
                .map(String::from)
        })
        .unwrap_or_else(|| "default".into());
    out.push(DockerContext {
        name: "default".into(),
        host: "unix:///var/run/docker.sock".into(),
        tls_dir: None,
        description: "Current DOCKER_HOST based configuration".into(),
        current: current == "default",
    });
    if let Ok(entries) = std::fs::read_dir(cfg.join("contexts/meta")) {
        for e in entries.flatten() {
            let Ok(s) = std::fs::read_to_string(e.path().join("meta.json")) else {
                continue;
            };
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&s) else {
                continue;
            };
            let name = v["Name"].as_str().unwrap_or_default().to_string();
            if name.is_empty() {
                continue;
            }
            let host = v["Endpoints"]["docker"]["Host"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let description = v["Metadata"]["Description"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            // `docker context create` keeps the certificates under the
            // SHA-256 of the context name.
            let digest =
                gtk::glib::compute_checksum_for_string(gtk::glib::ChecksumType::Sha256, &name)
                    .map(|d| d.to_string())
                    .unwrap_or_default();
            let tls = cfg.join("contexts/tls").join(digest).join("docker");
            out.push(DockerContext {
                current: current == name,
                tls_dir: tls.join("ca.pem").exists().then_some(tls),
                name,
                host,
                description,
            });
        }
    }
    out
}

/// Where to find ca.pem, cert.pem and key.pem for a TLS connection.
fn tls_dir(context_dir: Option<&Path>) -> Option<PathBuf> {
    let configured = crate::config::get().tls_cert_dir;
    let candidates = [
        context_dir.map(Path::to_path_buf),
        (!configured.is_empty()).then(|| PathBuf::from(configured)),
        std::env::var_os("DOCKER_CERT_PATH").map(PathBuf::from),
        docker_config_dir(),
    ];
    candidates.into_iter().flatten().find(|d| {
        ["ca.pem", "cert.pem", "key.pem"]
            .iter()
            .all(|f| d.join(f).exists())
    })
}

fn client_for_host(host: &str, context_tls: Option<&Path>) -> Result<Docker> {
    let tls = || -> Result<Docker> {
        let dir = tls_dir(context_tls).ok_or_else(|| {
            anyhow!(
                "TLS needs ca.pem, cert.pem and key.pem: set their directory in Preferences, or DOCKER_CERT_PATH"
            )
        })?;
        Docker::connect_with_ssl(
            host,
            &dir.join("key.pem"),
            &dir.join("cert.pem"),
            &dir.join("ca.pem"),
            120,
            bollard::API_DEFAULT_VERSION,
        )
        .with_context(|| format!("cannot use {host}"))
    };
    if host.starts_with("ssh://") {
        // Runs the ssh client: keys and known_hosts come from ~/.ssh, or
        // from the SSH agent when its socket is available.
        return Docker::connect_with_ssh(host, 120, bollard::API_DEFAULT_VERSION, None)
            .with_context(|| format!("cannot use {host}"));
    }
    if host.starts_with("https://") {
        return tls();
    }
    if host.starts_with("tcp://")
        && (context_tls.is_some()
            || std::env::var_os("DOCKER_TLS_VERIFY").is_some_and(|v| !v.is_empty())
            || crate::config::get().tls_verify && tls_dir(None).is_some())
    {
        return tls();
    }
    if let Some(path) = host.strip_prefix("unix://") {
        Docker::connect_with_unix(path, 120, bollard::API_DEFAULT_VERSION)
            .with_context(|| format!("cannot use socket {path}"))
    } else if host.starts_with('/') {
        Docker::connect_with_unix(host, 120, bollard::API_DEFAULT_VERSION)
            .with_context(|| format!("cannot use socket {host}"))
    } else if host.starts_with("tcp://") || host.starts_with("http://") {
        let addr = host.replacen("tcp://", "http://", 1);
        Docker::connect_with_http(&addr, 120, bollard::API_DEFAULT_VERSION)
            .with_context(|| format!("cannot use {host}"))
    } else {
        Docker::connect_with_host(host).with_context(|| format!("cannot use {host}"))
    }
}

async fn try_host(host: &str, context_tls: Option<&Path>) -> Result<(Docker, EngineInfo)> {
    let docker = client_for_host(host, context_tls)?;
    let docker = docker
        .negotiate_version()
        .await
        .with_context(|| format!("no engine answers on {host}"))?;
    let info = fetch_info(&docker, host).await?;
    Ok((docker, info))
}

pub async fn fetch_info(docker: &Docker, host: &str) -> Result<EngineInfo> {
    let version = docker.version().await?;
    let info = docker.info().await?;
    let product = version
        .components
        .as_ref()
        .and_then(|c| c.first())
        .map(|c| c.name.clone())
        .filter(|n| !n.is_empty() && n != "Engine")
        .unwrap_or_else(|| "Docker Engine".into());
    let rootless = info
        .security_options
        .as_ref()
        .map(|o| o.iter().any(|s| s.contains("rootless")))
        .unwrap_or(false);
    Ok(EngineInfo {
        host: host.to_string(),
        product,
        version: version.version.unwrap_or_default(),
        api_version: version.api_version.unwrap_or_default(),
        os: info.operating_system.unwrap_or_default(),
        kernel: info.kernel_version.unwrap_or_default(),
        arch: info.architecture.unwrap_or_default(),
        name: info.name.unwrap_or_default(),
        ncpu: info.ncpu.unwrap_or(0),
        mem_total: info.mem_total.unwrap_or(0),
        storage_driver: info.driver.unwrap_or_default(),
        root_dir: info.docker_root_dir.unwrap_or_default(),
        cgroup: info
            .cgroup_version
            .map(|v| format!("v{}", v.to_string().trim_start_matches('v')))
            .unwrap_or_default(),
        containers: info.containers.unwrap_or(0),
        running: info.containers_running.unwrap_or(0),
        paused: info.containers_paused.unwrap_or(0),
        stopped: info.containers_stopped.unwrap_or(0),
        images: info.images.unwrap_or(0),
        rootless,
    })
}

/// Connect according to `req`, and on success make it the shared client.
/// The engine socket exists but the user may not open it (typically: Docker
/// running as root and the user is not in the `docker` group).
#[derive(Debug, Clone)]
pub struct PermissionDenied {
    pub socket: String,
}

impl std::fmt::Display for PermissionDenied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "permission denied on {}", self.socket)
    }
}

impl std::error::Error for PermissionDenied {}

fn is_permission_denied(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        c.downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.kind() == std::io::ErrorKind::PermissionDenied)
    }) || format!("{e:#}").contains("os error 13")
}

pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Outcome of [`grant_socket_access`].
pub enum GrantResult {
    /// The user can use the socket right away.
    Granted,
    /// The user dismissed the password prompt.
    Cancelled,
}

/// Let the current user open `socket` (asks for the administrator password
/// through polkit): add them to the socket's group, which lasts but needs a
/// new login, and give them an ACL on the socket, which works right away
/// until the daemon re-creates its socket.
pub async fn grant_socket_access(socket: &str) -> Result<GrantResult> {
    let out = host_command(grant_command(socket)).await?;
    Ok(if out.contains("BALEINE_CANCELLED") {
        GrantResult::Cancelled
    } else {
        GrantResult::Granted
    })
}

fn grant_command(socket: &str) -> String {
    format!(
        "s={sock}; u=$(id -un); g=$(stat -L -c %G \"$s\"); \
         pkexec sh -c 'if [ \"$3\" != root ]; then usermod -aG \"$3\" \"$1\" || exit 1; fi; \
         if command -v setfacl >/dev/null 2>&1; then setfacl -m \"u:$1:rw\" \"$(readlink -f \"$2\")\"; fi' sh \"$u\" \"$s\" \"$g\"; \
         rc=$?; if [ $rc = 126 ] || [ $rc = 127 ]; then echo BALEINE_CANCELLED; exit 0; fi; exit $rc",
        sock = shell_quote(socket)
    )
}

/// Is Podman installed on the host (outside the sandbox)?
pub async fn podman_available() -> bool {
    host_command("command -v podman".into()).await.is_ok()
}

/// Start Podman's rootless API socket now and at every login.
pub async fn enable_podman_socket() -> Result<String> {
    host_command("systemctl --user enable --now podman.socket".into()).await
}

pub async fn connect(req: ConnectionRequest) -> Result<EngineInfo> {
    let mut hosts: Vec<(String, Option<PathBuf>)> = Vec::new();
    match req.mode.as_str() {
        "host" if !req.host.trim().is_empty() => hosts.push((req.host.trim().to_string(), None)),
        "context" if !req.context.is_empty() => {
            let ctx = list_contexts()
                .into_iter()
                .find(|c| c.name == req.context)
                .ok_or_else(|| anyhow!("Docker context “{}” not found", req.context))?;
            hosts.push((ctx.host, ctx.tls_dir));
        }
        _ => {
            if let Ok(h) = std::env::var("DOCKER_HOST")
                && !h.is_empty()
            {
                hosts.push((h, None));
            }
            if let Some(ctx) = list_contexts()
                .into_iter()
                .find(|c| c.current && c.name != "default")
            {
                hosts.push((ctx.host, ctx.tls_dir));
            }
            for (_, p) in existing_sockets() {
                hosts.push((format!("unix://{}", p.display()), None));
            }
        }
    }
    if hosts.is_empty() {
        disconnect();
        return Err(anyhow!(
            "No container engine socket was found. Start Docker or Podman, or set a custom engine address in Preferences."
        ));
    }
    let mut last_err = None;
    let mut denied = None;
    for (host, tls) in hosts {
        match try_host(&host, tls.as_deref()).await {
            Ok((docker, info)) => {
                *CLIENT.write().unwrap_or_else(|e| e.into_inner()) = Some(docker);
                *HOST.write().unwrap_or_else(|e| e.into_inner()) = Some(host.clone());
                return Ok(info);
            }
            Err(e) => {
                if denied.is_none() && is_permission_denied(&e) {
                    denied = Some(host.trim_start_matches("unix://").to_string());
                }
                last_err = Some(e);
            }
        }
    }
    disconnect();
    // A socket we may not open is more useful to report than "not found"
    // errors from the other candidates.
    if let Some(socket) = denied {
        return Err(anyhow::Error::new(PermissionDenied { socket }));
    }
    Err(last_err.unwrap_or_else(|| anyhow!("cannot connect")))
}

/// Run a shell command on the host (through `flatpak-spawn --host` when
/// sandboxed). Returns combined output on success.
pub async fn host_command(cmd: String) -> Result<String> {
    let mut command = if in_flatpak() {
        let mut c = tokio::process::Command::new("flatpak-spawn");
        c.args(["--host", "sh", "-c", &cmd]);
        c
    } else {
        let mut c = tokio::process::Command::new("sh");
        c.args(["-c", &cmd]);
        c
    };
    let out = command
        .output()
        .await
        .with_context(|| format!("cannot run “{cmd}”"))?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if out.status.success() {
        Ok(text)
    } else {
        Err(anyhow!("“{cmd}” failed: {}", text.trim()))
    }
}

/// Output of a streamed host command.
#[derive(Debug, Clone)]
pub enum HostOutput {
    Line(String),
    /// The command ended: Ok on exit status 0, otherwise the error.
    Exit(std::result::Result<(), String>),
}

/// Run a shell command on the host and stream its output, stdout and stderr
/// merged, line by line. `env` is passed to the command. Dropping the receiver
/// stops the command with SIGTERM (forwarded to the host by flatpak-spawn).
pub fn host_stream(cmd: String, env: Vec<(String, String)>) -> async_channel::Receiver<HostOutput> {
    crate::runtime::channel(512, move |tx| async move {
        use tokio::io::AsyncBufReadExt;
        // 2>&1 inside the shell keeps the order of both streams.
        let script = format!("exec 2>&1; {cmd}");
        let mut command = if in_flatpak() {
            let mut c = tokio::process::Command::new("flatpak-spawn");
            c.arg("--host");
            for (k, v) in &env {
                c.arg(format!("--env={k}={v}"));
            }
            c.args(["sh", "-c", &script]);
            c
        } else {
            let mut c = tokio::process::Command::new("sh");
            c.args(["-c", &script]);
            c.envs(env.iter().map(|(k, v)| (k, v)));
            c
        };
        command
            .stdout(std::process::Stdio::piped())
            .stdin(std::process::Stdio::null());
        let mut child = match command.spawn() {
            Ok(c) => c,
            Err(e) => {
                let _ = tx
                    .send(HostOutput::Exit(Err(format!("cannot run “{cmd}”: {e}"))))
                    .await;
                return;
            }
        };
        let stdout = child.stdout.take();
        let mut lines = stdout.map(|o| tokio::io::BufReader::new(o).lines());
        let mut stopped = false;
        if let Some(lines) = lines.as_mut() {
            while let Ok(Some(line)) = lines.next_line().await {
                if tx.send(HostOutput::Line(line)).await.is_err() {
                    stopped = true;
                    break;
                }
            }
        }
        if stopped {
            if let Some(pid) = child.id() {
                let _ = tokio::process::Command::new("kill")
                    .args(["-TERM", &pid.to_string()])
                    .status()
                    .await;
            }
            let _ = child.wait().await;
            return;
        }
        let result = match child.wait().await {
            Ok(s) if s.success() => Ok(()),
            Ok(s) => Err(format!("exit status {}", s.code().unwrap_or(-1))),
            Err(e) => Err(e.to_string()),
        };
        let _ = tx.send(HostOutput::Exit(result)).await;
    })
}

/// The address of the connected engine, for command-line tools run on the host.
pub fn current_host() -> Option<String> {
    HOST.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Default command to start the engine, guessed from what is installed.
pub fn default_start_command() -> String {
    "if systemctl --user cat docker.service >/dev/null 2>&1; then systemctl --user start docker; \
     elif systemctl cat docker.service >/dev/null 2>&1; then pkexec systemctl start docker.socket docker.service; \
     else systemctl --user start podman.socket; fi"
        .into()
}

pub fn default_stop_command() -> String {
    "if systemctl --user is-active -q docker.service; then systemctl --user stop docker; \
     elif systemctl is-active -q docker.service; then pkexec systemctl stop docker.socket docker.service; \
     else systemctl --user stop podman.socket podman.service; fi"
        .into()
}

pub fn start_command() -> String {
    let s = crate::config::get().start_command;
    if s.trim().is_empty() {
        default_start_command()
    } else {
        s
    }
}

pub fn stop_command() -> String {
    let s = crate::config::get().stop_command;
    if s.trim().is_empty() {
        default_stop_command()
    } else {
        s
    }
}

#[cfg(test)]
mod grant_tests {
    use std::process::Command;

    /// Runs the generated command with fake pkexec/usermod/setfacl that log
    /// their arguments, to check quoting and the cancel detection.
    fn run(socket: &str, pkexec_rc: i32) -> (i32, String, String) {
        let dir =
            std::env::temp_dir().join(format!("baleine-grant-{}-{pkexec_rc}", std::process::id()));
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let log = dir.join("log");
        let write = |name: &str, body: String| {
            let p = bin.join(name);
            std::fs::write(&p, body).unwrap();
            Command::new("chmod").arg("+x").arg(&p).status().unwrap();
        };
        let log_s = log.display().to_string();
        write(
            "pkexec",
            format!("#!/bin/sh\n[ {pkexec_rc} = 0 ] || exit {pkexec_rc}\nexec \"$@\"\n"),
        );
        write(
            "usermod",
            format!("#!/bin/sh\necho \"usermod $*\" >> {log_s}\n"),
        );
        write(
            "setfacl",
            format!("#!/bin/sh\necho \"setfacl $*\" >> {log_s}\n"),
        );
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
        let out = Command::new("sh")
            .arg("-c")
            .arg(super::grant_command(socket))
            .env("PATH", path)
            .output()
            .unwrap();
        let logged = std::fs::read_to_string(&log).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into(),
            logged,
        )
    }

    #[test]
    fn grants_group_and_acl() {
        // A file we own stands in for the socket: its group is our primary group.
        let f = std::env::temp_dir().join("baleine grant 'socket'");
        std::fs::write(&f, "").unwrap();
        let (rc, out, log) = run(f.to_str().unwrap(), 0);
        let _ = std::fs::remove_file(&f);
        let group =
            String::from_utf8(Command::new("id").arg("-gn").output().unwrap().stdout).unwrap();
        let user =
            String::from_utf8(Command::new("id").arg("-un").output().unwrap().stdout).unwrap();
        assert_eq!(rc, 0);
        assert!(!out.contains("BALEINE_CANCELLED"));
        assert!(
            log.contains(&format!("usermod -aG {} {}", group.trim(), user.trim())),
            "{log}"
        );
        assert!(
            log.contains(&format!("setfacl -m u:{}:rw {}", user.trim(), f.display())),
            "{log}"
        );
    }

    #[test]
    fn dismissed_prompt_is_a_cancel() {
        let (rc, out, log) = run("/dev/null", 126);
        assert_eq!(rc, 0);
        assert!(out.contains("BALEINE_CANCELLED"));
        assert!(log.is_empty());
    }

    #[test]
    fn failure_is_an_error() {
        let (rc, _, _) = run("/dev/null", 1);
        assert_ne!(rc, 0);
    }
}
