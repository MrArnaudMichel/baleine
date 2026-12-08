//! Engine operations used by the UI. Every function here is meant to run on the
//! Tokio runtime (see `runtime::run`), and returns plain data the UI can show.

use crate::engine::docker;
use anyhow::{Result, anyhow};
use bollard::models::*;
use bollard::query_parameters as qp;
use futures_util::StreamExt;
use std::collections::HashMap;

// ───────────────────────────── Containers ─────────────────────────────

#[derive(Debug, Clone)]
pub struct Port {
    pub ip: String,
    pub public: Option<u16>,
    pub private: u16,
    pub proto: String,
}

impl Port {
    pub fn label(&self) -> String {
        match self.public {
            Some(p) => format!("{}:{}", p, self.private),
            None => format!("{}/{}", self.private, self.proto),
        }
    }
    pub fn url(&self) -> Option<String> {
        self.public.filter(|_| self.proto == "tcp").map(|p| {
            let host = if self.ip.is_empty() || self.ip == "0.0.0.0" || self.ip == "::" {
                "localhost".to_string()
            } else if self.ip.contains(':') {
                format!("[{}]", self.ip)
            } else {
                self.ip.clone()
            };
            format!("http://{host}:{p}")
        })
    }
}

#[derive(Debug, Clone)]
pub struct Container {
    pub id: String,
    pub name: String,
    pub image: String,
    pub image_id: String,
    pub command: String,
    pub created: i64,
    pub state: String,
    pub status: String,
    pub health: Option<String>,
    pub ports: Vec<Port>,
    #[allow(dead_code)]
    pub labels: HashMap<String, String>,
    pub project: Option<String>,
    pub service: Option<String>,
    pub mounts: Vec<String>,
}

impl Container {
    pub fn is_running(&self) -> bool {
        self.state == "running" || self.state == "restarting"
    }
    pub fn is_paused(&self) -> bool {
        self.state == "paused"
    }
    /// Key used for the status CSS class.
    pub fn status_class(&self) -> &'static str {
        if self.health.as_deref() == Some("unhealthy") {
            return "status-unhealthy";
        }
        match self.state.as_str() {
            "running" => "status-running",
            "paused" => "status-paused",
            "restarting" => "status-restarting",
            "dead" => "status-dead",
            "created" => "status-created",
            _ => "status-exited",
        }
    }
}

fn enum_str<T: std::fmt::Display>(v: &Option<T>) -> String {
    v.as_ref()
        .map(|s| s.to_string().to_lowercase())
        .unwrap_or_default()
}

fn to_container(c: ContainerSummary) -> Container {
    let labels = c.labels.unwrap_or_default();
    let mut ports: Vec<Port> = c
        .ports
        .unwrap_or_default()
        .into_iter()
        .map(|p| Port {
            ip: p.ip.unwrap_or_default(),
            public: p.public_port,
            private: p.private_port,
            proto: enum_str(&p.typ).if_empty("tcp"),
        })
        .collect();
    // IPv4 and IPv6 bindings of the same port show up twice: keep one.
    ports.sort_by_key(|p| (p.private, p.public, p.ip.contains(':')));
    ports.dedup_by(|a, b| a.private == b.private && a.public == b.public && a.proto == b.proto);
    let name = c
        .names
        .and_then(|n| n.into_iter().next())
        .map(|n| n.trim_start_matches('/').to_string())
        .unwrap_or_default();
    let project = labels
        .get("com.docker.compose.project")
        .or_else(|| labels.get("io.podman.compose.project"))
        .cloned();
    let service = labels.get("com.docker.compose.service").cloned();
    let health = c
        .health
        .and_then(|h| h.status)
        .map(|s| s.to_string().to_lowercase())
        .filter(|s| !s.is_empty() && s != "none");
    Container {
        id: c.id.unwrap_or_default(),
        name,
        image: c.image.unwrap_or_default(),
        image_id: c.image_id.unwrap_or_default(),
        command: c.command.unwrap_or_default(),
        created: c.created.unwrap_or(0),
        state: enum_str(&c.state),
        status: c.status.unwrap_or_default(),
        health,
        ports,
        project,
        service,
        mounts: c
            .mounts
            .unwrap_or_default()
            .into_iter()
            .filter_map(|m| m.name.or(m.source))
            .collect(),
        labels,
    }
}

trait IfEmpty {
    fn if_empty(self, default: &str) -> String;
}
impl IfEmpty for String {
    fn if_empty(self, default: &str) -> String {
        if self.is_empty() {
            default.to_string()
        } else {
            self
        }
    }
}

pub async fn list_containers() -> Result<Vec<Container>> {
    let list = docker()?
        .list_containers(Some(qp::ListContainersOptions {
            all: true,
            ..Default::default()
        }))
        .await?;
    let mut v: Vec<Container> = list.into_iter().map(to_container).collect();
    v.sort_by_key(|c| std::cmp::Reverse(c.created));
    Ok(v)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainerAction {
    Start,
    Stop,
    Restart,
    Pause,
    Unpause,
    Kill,
    Remove,
}

pub async fn container_action(id: String, action: ContainerAction) -> Result<()> {
    let d = docker()?;
    match action {
        ContainerAction::Start => {
            d.start_container(&id, None::<qp::StartContainerOptions>)
                .await?;
        }
        ContainerAction::Stop => {
            d.stop_container(&id, None::<qp::StopContainerOptions>)
                .await?;
        }
        ContainerAction::Restart => {
            d.restart_container(&id, None::<qp::RestartContainerOptions>)
                .await?
        }
        ContainerAction::Pause => d.pause_container(&id).await?,
        ContainerAction::Unpause => d.unpause_container(&id).await?,
        ContainerAction::Kill => {
            d.kill_container(&id, None::<qp::KillContainerOptions>)
                .await?
        }
        ContainerAction::Remove => {
            d.remove_container(
                &id,
                Some(qp::RemoveContainerOptions {
                    force: true,
                    v: false,
                    link: false,
                }),
            )
            .await?
        }
    }
    Ok(())
}

pub async fn rename_container(id: String, name: String) -> Result<()> {
    docker()?
        .rename_container(&id, qp::RenameContainerOptions { name })
        .await?;
    Ok(())
}

pub async fn inspect_container(id: String) -> Result<ContainerInspectResponse> {
    Ok(docker()?
        .inspect_container(&id, None::<qp::InspectContainerOptions>)
        .await?)
}

pub async fn inspect_container_json(id: String) -> Result<String> {
    let v = inspect_container(id).await?;
    Ok(serde_json::to_string_pretty(&v)?)
}

pub async fn prune_containers() -> Result<i64> {
    let r = docker()?
        .prune_containers(None::<qp::PruneContainersOptions>)
        .await?;
    Ok(r.space_reclaimed.unwrap_or(0))
}

pub async fn top_processes(id: String) -> Result<(Vec<String>, Vec<Vec<String>>)> {
    let r = docker()?.top_processes(&id, None::<qp::TopOptions>).await?;
    Ok((
        r.titles.unwrap_or_default(),
        r.processes.unwrap_or_default(),
    ))
}

/// Create a new image from a container's current state.
pub async fn commit_container(id: String, repo: String, tag: String) -> Result<String> {
    let r = docker()?
        .commit_container(
            qp::CommitContainerOptions {
                container: Some(id),
                repo: Some(repo),
                tag: Some(tag),
                pause: true,
                ..Default::default()
            },
            ContainerConfig::default(),
        )
        .await?;
    Ok(r.id)
}

/// A line of logs or exec output, with the stream it came from.
#[derive(Debug, Clone)]
pub enum OutputChunk {
    Stdout(Vec<u8>),
    Stderr(Vec<u8>),
    Error(String),
    End,
}

impl From<bollard::container::LogOutput> for OutputChunk {
    fn from(o: bollard::container::LogOutput) -> Self {
        use bollard::container::LogOutput as L;
        match o {
            L::StdErr { message } => OutputChunk::Stderr(message.to_vec()),
            L::StdOut { message } | L::Console { message } | L::StdIn { message } => {
                OutputChunk::Stdout(message.to_vec())
            }
        }
    }
}

/// Stream container logs into the returned channel.
pub fn stream_logs(
    id: String,
    tail: u32,
    timestamps: bool,
    follow: bool,
) -> async_channel::Receiver<OutputChunk> {
    crate::runtime::channel(512, move |tx| async move {
        let d = match docker() {
            Ok(d) => d,
            Err(e) => {
                let _ = tx.send(OutputChunk::Error(e.to_string())).await;
                return;
            }
        };
        let mut s = d.logs(
            &id,
            Some(qp::LogsOptions {
                follow,
                stdout: true,
                stderr: true,
                timestamps,
                tail: if tail == 0 {
                    "all".into()
                } else {
                    tail.to_string()
                },
                ..Default::default()
            }),
        );
        while let Some(item) = s.next().await {
            let chunk = match item {
                Ok(o) => o.into(),
                Err(e) => OutputChunk::Error(e.to_string()),
            };
            if tx.send(chunk).await.is_err() {
                return;
            }
        }
        let _ = tx.send(OutputChunk::End).await;
    })
}

// ───────────────────────────── Stats ─────────────────────────────

#[derive(Debug, Clone, Copy, Default)]
pub struct Stats {
    pub cpu_percent: f64,
    pub mem_usage: u64,
    pub mem_limit: u64,
    pub net_rx: u64,
    pub net_tx: u64,
    pub blk_read: u64,
    pub blk_write: u64,
    pub pids: u64,
}

pub fn compute_stats(s: &ContainerStatsResponse) -> Stats {
    let mut out = Stats::default();
    if let (Some(cpu), Some(pre)) = (&s.cpu_stats, &s.precpu_stats) {
        let total = cpu
            .cpu_usage
            .as_ref()
            .and_then(|u| u.total_usage)
            .unwrap_or(0);
        let pre_total = pre
            .cpu_usage
            .as_ref()
            .and_then(|u| u.total_usage)
            .unwrap_or(0);
        let sys = cpu.system_cpu_usage.unwrap_or(0);
        let pre_sys = pre.system_cpu_usage.unwrap_or(0);
        let ncpu = cpu
            .online_cpus
            .map(|n| n as f64)
            .or_else(|| {
                cpu.cpu_usage
                    .as_ref()
                    .and_then(|u| u.percpu_usage.as_ref())
                    .map(|p| p.len() as f64)
            })
            .unwrap_or(1.0)
            .max(1.0);
        let cpu_delta = total.saturating_sub(pre_total) as f64;
        let sys_delta = sys.saturating_sub(pre_sys) as f64;
        if sys_delta > 0.0 && cpu_delta > 0.0 {
            out.cpu_percent = cpu_delta / sys_delta * ncpu * 100.0;
        }
    }
    if let Some(m) = &s.memory_stats {
        let usage = m.usage.unwrap_or(0);
        let cache = m
            .stats
            .as_ref()
            .and_then(|st| {
                st.get("inactive_file")
                    .or_else(|| st.get("total_inactive_file"))
                    .or_else(|| st.get("cache"))
            })
            .copied()
            .unwrap_or(0);
        out.mem_usage = usage.saturating_sub(cache);
        out.mem_limit = m.limit.unwrap_or(0);
    }
    if let Some(nets) = &s.networks {
        for n in nets.values() {
            out.net_rx += n.rx_bytes.unwrap_or(0);
            out.net_tx += n.tx_bytes.unwrap_or(0);
        }
    }
    if let Some(entries) = s
        .blkio_stats
        .as_ref()
        .and_then(|b| b.io_service_bytes_recursive.as_ref())
    {
        for e in entries {
            match e.op.as_deref().map(str::to_lowercase).as_deref() {
                Some("read") => out.blk_read += e.value.unwrap_or(0),
                Some("write") => out.blk_write += e.value.unwrap_or(0),
                _ => {}
            }
        }
    }
    out.pids = s.pids_stats.as_ref().and_then(|p| p.current).unwrap_or(0);
    out
}

/// One stats sample per running container (concurrently).
pub async fn stats_snapshot(ids: Vec<String>) -> Result<HashMap<String, Stats>> {
    let d = docker()?;
    let futs = ids.into_iter().map(|id| {
        let d = d.clone();
        async move {
            let mut s = d.stats(
                &id,
                Some(qp::StatsOptions {
                    stream: false,
                    one_shot: false,
                }),
            );
            let r = tokio::time::timeout(std::time::Duration::from_secs(6), s.next()).await;
            match r {
                Ok(Some(Ok(st))) => Some((id, compute_stats(&st))),
                _ => None,
            }
        }
    });
    Ok(futures_util::future::join_all(futs)
        .await
        .into_iter()
        .flatten()
        .collect())
}

pub fn stream_stats(id: String) -> async_channel::Receiver<Result<Stats, String>> {
    crate::runtime::channel(8, move |tx| async move {
        let d = match docker() {
            Ok(d) => d,
            Err(e) => {
                let _ = tx.send(Err(e.to_string())).await;
                return;
            }
        };
        let mut s = d.stats(
            &id,
            Some(qp::StatsOptions {
                stream: true,
                one_shot: false,
            }),
        );
        while let Some(item) = s.next().await {
            let v = item.map(|st| compute_stats(&st)).map_err(|e| e.to_string());
            if tx.send(v).await.is_err() {
                return;
            }
        }
    })
}

// ───────────────────────────── Exec ─────────────────────────────

pub enum ExecInput {
    Data(Vec<u8>),
    Resize(u16, u16),
}

pub struct ExecSession {
    pub output: async_channel::Receiver<OutputChunk>,
    pub input: async_channel::Sender<ExecInput>,
}

/// Start an interactive process in a container. Output and input are bridged
/// through channels; the session ends when the process exits or when both
/// channels are dropped.
pub fn exec_session(id: String, cmd: Vec<String>, tty: bool, cols: u16, rows: u16) -> ExecSession {
    let (in_tx, in_rx) = async_channel::unbounded::<ExecInput>();
    let output = crate::runtime::channel(256, move |tx| async move {
        let res: Result<()> = async {
            let d = docker()?;
            let exec = d
                .create_exec(
                    &id,
                    bollard::models::ExecConfig {
                        attach_stdin: Some(true),
                        attach_stdout: Some(true),
                        attach_stderr: Some(true),
                        tty: Some(tty),
                        cmd: Some(cmd),
                        env: Some(vec![
                            "TERM=xterm-256color".into(),
                            format!("COLUMNS={cols}"),
                            format!("LINES={rows}"),
                        ]),
                        ..Default::default()
                    },
                )
                .await?;
            let started = d
                .start_exec(
                    &exec.id,
                    Some(bollard::exec::StartExecOptions {
                        detach: false,
                        tty,
                        output_capacity: None,
                    }),
                )
                .await?;
            let bollard::exec::StartExecResults::Attached {
                mut output,
                mut input,
            } = started
            else {
                return Err(anyhow!("exec started detached"));
            };
            if tty {
                let _ = d
                    .resize_exec(
                        &exec.id,
                        qp::ResizeExecOptions {
                            h: rows as i32,
                            w: cols as i32,
                        },
                    )
                    .await;
            }
            let exec_id = exec.id.clone();
            let d2 = d.clone();
            let writer = tokio::spawn(async move {
                use tokio::io::AsyncWriteExt;
                while let Ok(msg) = in_rx.recv().await {
                    match msg {
                        ExecInput::Data(bytes) => {
                            if input.write_all(&bytes).await.is_err() {
                                break;
                            }
                            let _ = input.flush().await;
                        }
                        ExecInput::Resize(c, r) => {
                            let _ = d2
                                .resize_exec(
                                    &exec_id,
                                    qp::ResizeExecOptions {
                                        h: r as i32,
                                        w: c as i32,
                                    },
                                )
                                .await;
                        }
                    }
                }
                let _ = input.shutdown().await;
            });
            while let Some(item) = output.next().await {
                let chunk = match item {
                    Ok(o) => o.into(),
                    Err(e) => OutputChunk::Error(e.to_string()),
                };
                if tx.send(chunk).await.is_err() {
                    break;
                }
            }
            writer.abort();
            Ok(())
        }
        .await;
        if let Err(e) = res {
            let _ = tx.send(OutputChunk::Error(e.to_string())).await;
        }
        let _ = tx.send(OutputChunk::End).await;
    });
    ExecSession {
        output,
        input: in_tx,
    }
}

/// Run a command to completion and capture its stdout (used by the file browser).
pub async fn exec_capture(id: String, cmd: Vec<String>) -> Result<(String, String)> {
    let d = docker()?;
    let exec = d
        .create_exec(
            &id,
            bollard::models::ExecConfig {
                attach_stdout: Some(true),
                attach_stderr: Some(true),
                cmd: Some(cmd),
                ..Default::default()
            },
        )
        .await?;
    let started = d.start_exec(&exec.id, None).await?;
    let mut out = Vec::new();
    let mut err = Vec::new();
    if let bollard::exec::StartExecResults::Attached { mut output, .. } = started {
        while let Some(item) = output.next().await {
            match item? {
                bollard::container::LogOutput::StdErr { message } => {
                    err.extend_from_slice(&message)
                }
                o => out.extend_from_slice(&o.into_bytes()),
            }
        }
    }
    Ok((
        String::from_utf8_lossy(&out).into_owned(),
        String::from_utf8_lossy(&err).into_owned(),
    ))
}

// ───────────────────────────── Files ─────────────────────────────

#[derive(Debug, Clone)]
pub struct FileEntry {
    pub name: String,
    pub is_dir: bool,
    pub is_link: bool,
    pub size: i64,
    pub mode: String,
    pub modified: String,
}

/// List a directory inside a container using `ls`, which works with both
/// GNU coreutils and busybox.
pub async fn list_dir(id: String, path: String) -> Result<Vec<FileEntry>> {
    let (out, err) = exec_capture(
        id,
        vec!["ls".into(), "-lA".into(), "--".into(), path.clone()],
    )
    .await?;
    if out.trim().is_empty() && !err.trim().is_empty() {
        return Err(anyhow!(err.trim().to_string()));
    }
    let mut entries = Vec::new();
    for line in out.lines() {
        if line.starts_with("total ") || line.trim().is_empty() {
            continue;
        }
        // perms links owner group size month day time/year name...
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 9 {
            continue;
        }
        let mode = parts[0].to_string();
        // Device files have "maj, min" instead of a size.
        let (size, date_start) = if parts[4].ends_with(',') {
            (0, 6)
        } else {
            (parts[4].parse().unwrap_or(0), 5)
        };
        if parts.len() < date_start + 4 {
            continue;
        }
        let modified = parts[date_start..date_start + 3].join(" ");
        let mut name = parts[date_start + 3..].join(" ");
        let is_link = mode.starts_with('l');
        if is_link && let Some(i) = name.find(" -> ") {
            name.truncate(i);
        }
        entries.push(FileEntry {
            is_dir: mode.starts_with('d'),
            is_link,
            name,
            size,
            mode,
            modified,
        });
    }
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(entries)
}

/// Download a file or folder from a container as a tar archive.
pub async fn download_path(id: String, path: String) -> Result<Vec<u8>> {
    let mut s =
        docker()?.download_from_container(&id, Some(qp::DownloadFromContainerOptions { path }));
    let mut buf = Vec::new();
    while let Some(chunk) = s.next().await {
        buf.extend_from_slice(&chunk?);
    }
    Ok(buf)
}

/// Extract the first regular file of a tar archive.
pub fn first_file_from_tar(data: &[u8]) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut ar = tar::Archive::new(data);
    for entry in ar.entries()? {
        let mut entry = entry?;
        if entry.header().entry_type().is_file() {
            let mut out = Vec::new();
            entry.read_to_end(&mut out)?;
            return Ok(out);
        }
    }
    Err(anyhow!("the archive contains no regular file"))
}

/// Upload a local file into a directory of the container.
pub async fn upload_file(id: String, dir: String, name: String, data: Vec<u8>) -> Result<()> {
    let mut builder = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_size(data.len() as u64);
    header.set_mode(0o644);
    header.set_mtime(chrono::Utc::now().timestamp().max(0) as u64);
    header.set_cksum();
    builder.append_data(&mut header, &name, data.as_slice())?;
    let tar = builder.into_inner()?;
    docker()?
        .upload_to_container(
            &id,
            Some(qp::UploadToContainerOptions {
                path: dir,
                ..Default::default()
            }),
            bollard::body_full(tar.into()),
        )
        .await?;
    Ok(())
}

// ───────────────────────────── Images ─────────────────────────────

#[derive(Debug, Clone)]
pub struct Image {
    pub id: String,
    pub repo: String,
    pub tag: String,
    pub all_tags: Vec<String>,
    pub created: i64,
    pub size: i64,
    #[allow(dead_code)]
    pub containers: i64,
    pub in_use: bool,
    pub dangling: bool,
}

impl Image {
    pub fn reference(&self) -> String {
        if self.dangling {
            self.id.clone()
        } else {
            format!("{}:{}", self.repo, self.tag)
        }
    }
}

pub async fn list_images() -> Result<Vec<Image>> {
    let d = docker()?;
    let images = d.list_images(None::<qp::ListImagesOptions>).await?;
    // `containers` is often -1 (not computed); derive usage from the container list.
    let used: std::collections::HashSet<String> = d
        .list_containers(Some(qp::ListContainersOptions {
            all: true,
            ..Default::default()
        }))
        .await?
        .into_iter()
        .filter_map(|c| c.image_id)
        .collect();
    let mut out = Vec::new();
    for img in images {
        let in_use = used.contains(&img.id) || img.containers > 0;
        let tags: Vec<String> = img
            .repo_tags
            .iter()
            .filter(|t| *t != "<none>:<none>")
            .cloned()
            .collect();
        if tags.is_empty() {
            let repo = img
                .repo_digests
                .first()
                .and_then(|d| d.split('@').next())
                .unwrap_or("<none>")
                .to_string();
            out.push(Image {
                id: img.id.clone(),
                repo,
                tag: "<none>".into(),
                all_tags: vec![],
                created: img.created,
                size: img.size,
                containers: img.containers,
                in_use,
                dangling: true,
            });
        } else {
            for t in &tags {
                let (repo, tag) = match t.rfind(':') {
                    Some(i) if !t[i..].contains('/') => {
                        (t[..i].to_string(), t[i + 1..].to_string())
                    }
                    _ => (t.clone(), "latest".to_string()),
                };
                out.push(Image {
                    id: img.id.clone(),
                    repo,
                    tag,
                    all_tags: tags.clone(),
                    created: img.created,
                    size: img.size,
                    containers: img.containers,
                    in_use,
                    dangling: false,
                });
            }
        }
    }
    out.sort_by(|a, b| b.created.cmp(&a.created).then(a.repo.cmp(&b.repo)));
    Ok(out)
}

pub async fn remove_image(reference: String, force: bool) -> Result<()> {
    docker()?
        .remove_image(
            &reference,
            Some(qp::RemoveImageOptions {
                force,
                noprune: false,
                ..Default::default()
            }),
            None,
        )
        .await?;
    Ok(())
}

pub async fn prune_images(all: bool) -> Result<(usize, i64)> {
    let mut filters = HashMap::new();
    filters.insert(
        "dangling".to_string(),
        vec![if all { "false" } else { "true" }.to_string()],
    );
    let r = docker()?
        .prune_images(Some(qp::PruneImagesOptions {
            filters: Some(filters),
        }))
        .await?;
    Ok((
        r.images_deleted.map(|v| v.len()).unwrap_or(0),
        r.space_reclaimed.unwrap_or(0),
    ))
}

pub async fn tag_image(source: String, repo: String, tag: String) -> Result<()> {
    docker()?
        .tag_image(
            &source,
            Some(qp::TagImageOptions {
                repo: Some(repo),
                tag: Some(tag),
            }),
        )
        .await?;
    Ok(())
}

pub async fn inspect_image(reference: String) -> Result<ImageInspect> {
    Ok(docker()?
        .inspect_image(&reference, None::<qp::InspectImageOptions>)
        .await?)
}

pub async fn image_history(reference: String) -> Result<Vec<ImageHistoryResponseItem>> {
    Ok(docker()?.image_history(&reference).await?)
}

/// Progress of a pull or push, aggregated per layer.
#[derive(Debug, Clone)]
pub enum Progress {
    Status {
        id: Option<String>,
        status: String,
        current: i64,
        total: i64,
    },
    Error(String),
    Done,
}

fn split_reference(reference: &str) -> (String, String) {
    // Split "repo:tag" without breaking registry ports ("host:5000/img").
    match reference.rfind(':') {
        Some(i) if !reference[i..].contains('/') => {
            (reference[..i].to_string(), reference[i + 1..].to_string())
        }
        _ => (reference.to_string(), "latest".to_string()),
    }
}

pub fn pull_image(reference: String) -> async_channel::Receiver<Progress> {
    crate::runtime::channel(256, move |tx| async move {
        let d = match docker() {
            Ok(d) => d,
            Err(e) => {
                let _ = tx.send(Progress::Error(e.to_string())).await;
                return;
            }
        };
        let (image, tag) = split_reference(&reference);
        let mut s = d.create_image(
            Some(qp::CreateImageOptions {
                from_image: Some(image),
                tag: Some(tag),
                ..Default::default()
            }),
            None,
            None,
        );
        while let Some(item) = s.next().await {
            let p = match item {
                Ok(info) => {
                    if let Some(err) = info.error_detail.and_then(|e| e.message) {
                        Progress::Error(err)
                    } else {
                        let (current, total) = info
                            .progress_detail
                            .map(|p| (p.current.unwrap_or(0), p.total.unwrap_or(0)))
                            .unwrap_or((0, 0));
                        Progress::Status {
                            id: info.id,
                            status: info.status.unwrap_or_default(),
                            current,
                            total,
                        }
                    }
                }
                Err(e) => Progress::Error(e.to_string()),
            };
            let is_err = matches!(p, Progress::Error(_));
            if tx.send(p).await.is_err() || is_err {
                return;
            }
        }
        let _ = tx.send(Progress::Done).await;
    })
}

pub fn push_image(reference: String) -> async_channel::Receiver<Progress> {
    crate::runtime::channel(256, move |tx| async move {
        let d = match docker() {
            Ok(d) => d,
            Err(e) => {
                let _ = tx.send(Progress::Error(e.to_string())).await;
                return;
            }
        };
        let (image, tag) = split_reference(&reference);
        let creds = registry_credentials(&image);
        let mut s = d.push_image(
            &image,
            Some(qp::PushImageOptions {
                tag: Some(tag),
                ..Default::default()
            }),
            creds,
        );
        while let Some(item) = s.next().await {
            let p = match item {
                Ok(info) => {
                    if let Some(err) = info.error_detail.and_then(|e| e.message) {
                        Progress::Error(err)
                    } else {
                        let (current, total) = info
                            .progress_detail
                            .map(|p| (p.current.unwrap_or(0), p.total.unwrap_or(0)))
                            .unwrap_or((0, 0));
                        Progress::Status {
                            id: None,
                            status: info.status.unwrap_or_default(),
                            current,
                            total,
                        }
                    }
                }
                Err(e) => Progress::Error(e.to_string()),
            };
            let is_err = matches!(p, Progress::Error(_));
            if tx.send(p).await.is_err() || is_err {
                return;
            }
        }
        let _ = tx.send(Progress::Done).await;
    })
}

/// Credentials from `~/.docker/config.json` (only inline "auth" entries;
/// credential helpers live outside the sandbox).
fn registry_credentials(image: &str) -> Option<bollard::auth::DockerCredentials> {
    let registry = match image.split_once('/') {
        Some((first, _)) if first.contains('.') || first.contains(':') || first == "localhost" => {
            first.to_string()
        }
        _ => "https://index.docker.io/v1/".to_string(),
    };
    let home = std::env::var_os("HOME")?;
    let cfg =
        std::fs::read_to_string(std::path::Path::new(&home).join(".docker/config.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&cfg).ok()?;
    let auth = v["auths"][&registry]["auth"].as_str()?;
    use base64_decode as b64;
    let decoded = b64(auth)?;
    let (user, pass) = decoded.split_once(':')?;
    Some(bollard::auth::DockerCredentials {
        username: Some(user.to_string()),
        password: Some(pass.to_string()),
        serveraddress: Some(registry),
        ..Default::default()
    })
}

fn base64_decode(s: &str) -> Option<String> {
    let bytes = gtk::glib::base64_decode(s);
    String::from_utf8(bytes).ok()
}

#[derive(Debug, Clone)]
pub struct SearchResult {
    pub name: String,
    pub description: String,
    pub stars: i64,
    pub official: bool,
}

pub async fn search_images(term: String) -> Result<Vec<SearchResult>> {
    let r = docker()?
        .search_images(qp::SearchImagesOptions {
            term,
            limit: Some(50),
            ..Default::default()
        })
        .await?;
    let mut v: Vec<SearchResult> = r
        .into_iter()
        .map(|i| SearchResult {
            name: i.name.unwrap_or_default(),
            description: i.description.unwrap_or_default(),
            stars: i.star_count.unwrap_or(0),
            official: i.is_official.unwrap_or(false),
        })
        .collect();
    v.sort_by(|a, b| b.official.cmp(&a.official).then(b.stars.cmp(&a.stars)));
    Ok(v)
}

/// Write an image (with its layers) to a tar archive, like `docker save`.
pub async fn save_image(reference: String, dest: std::path::PathBuf) -> Result<u64> {
    use tokio::io::AsyncWriteExt;
    let mut s = docker()?.export_image(&reference, None::<qp::ExportImageOptions>);
    let mut f = tokio::fs::File::create(&dest).await?;
    let mut total = 0u64;
    while let Some(chunk) = s.next().await {
        let chunk = chunk?;
        total += chunk.len() as u64;
        f.write_all(&chunk).await?;
    }
    f.flush().await?;
    Ok(total)
}

pub async fn load_image(src: std::path::PathBuf) -> Result<String> {
    let data = tokio::fs::read(&src).await?;
    let mut s = docker()?.import_image(
        qp::ImportImageOptions {
            quiet: false,
            ..Default::default()
        },
        bollard::body_full(data.into()),
        None,
    );
    let mut log = String::new();
    while let Some(item) = s.next().await {
        let info = item?;
        if let Some(e) = info.error_detail.and_then(|e| e.message) {
            return Err(anyhow!(e));
        }
        if let Some(line) = info.stream.or(info.status) {
            log.push_str(&line);
        }
    }
    Ok(log.trim().to_string())
}

// ───────────────────────────── Run ─────────────────────────────

#[derive(Debug, Clone, Default)]
pub struct RunOptions {
    pub image: String,
    pub name: String,
    /// (host_port, container_port, proto)
    pub ports: Vec<(String, String, String)>,
    /// (host path or volume name, container path, read-only)
    pub volumes: Vec<(String, String, bool)>,
    pub env: Vec<(String, String)>,
    pub command: String,
    pub restart: String,
    pub auto_remove: bool,
    pub tty: bool,
    pub network: String,
    pub memory_mb: i64,
    pub cpus: f64,
    pub privileged: bool,
}

async fn image_exists(d: &bollard::Docker, image: &str) -> bool {
    d.inspect_image(image, None::<qp::InspectImageOptions>)
        .await
        .is_ok()
}

/// Pull (if needed), create and start a container. Returns its id.
pub async fn run_container(opts: RunOptions) -> Result<String> {
    let d = docker()?;
    if !image_exists(&d, &opts.image).await {
        let rx = pull_image(opts.image.clone());
        while let Ok(p) = rx.recv().await {
            if let Progress::Error(e) = p {
                return Err(anyhow!(e));
            }
        }
    }
    let mut exposed = Vec::new();
    let mut bindings: PortMap = HashMap::new();
    for (host, cont, proto) in &opts.ports {
        if cont.trim().is_empty() {
            continue;
        }
        let key = format!(
            "{}/{}",
            cont.trim(),
            if proto.is_empty() { "tcp" } else { proto }
        );
        exposed.push(key.clone());
        let b = PortBinding {
            host_ip: None,
            host_port: Some(host.trim().to_string()),
        };
        bindings
            .entry(key)
            .or_insert_with(|| Some(Vec::new()))
            .as_mut()
            .unwrap()
            .push(b);
    }
    let binds: Vec<String> = opts
        .volumes
        .iter()
        .filter(|(h, c, _)| !h.trim().is_empty() && !c.trim().is_empty())
        .map(|(h, c, ro)| format!("{}:{}{}", h.trim(), c.trim(), if *ro { ":ro" } else { "" }))
        .collect();
    let env: Vec<String> = opts
        .env
        .iter()
        .filter(|(k, _)| !k.trim().is_empty())
        .map(|(k, v)| format!("{}={}", k.trim(), v))
        .collect();
    let cmd = if opts.command.trim().is_empty() {
        None
    } else {
        Some(shell_words(&opts.command))
    };
    let restart = match opts.restart.as_str() {
        "always" => Some(RestartPolicyNameEnum::ALWAYS),
        "unless-stopped" => Some(RestartPolicyNameEnum::UNLESS_STOPPED),
        "on-failure" => Some(RestartPolicyNameEnum::ON_FAILURE),
        _ => None,
    };
    let host_config = HostConfig {
        port_bindings: Some(bindings),
        binds: Some(binds),
        auto_remove: Some(opts.auto_remove),
        restart_policy: restart.map(|name| RestartPolicy {
            name: Some(name),
            maximum_retry_count: None,
        }),
        network_mode: if opts.network.is_empty() {
            None
        } else {
            Some(opts.network.clone())
        },
        memory: if opts.memory_mb > 0 {
            Some(opts.memory_mb * 1024 * 1024)
        } else {
            None
        },
        nano_cpus: if opts.cpus > 0.0 {
            Some((opts.cpus * 1e9) as i64)
        } else {
            None
        },
        privileged: Some(opts.privileged),
        ..Default::default()
    };
    let body = ContainerCreateBody {
        image: Some(opts.image.clone()),
        env: Some(env),
        cmd,
        exposed_ports: Some(exposed),
        tty: Some(opts.tty),
        open_stdin: Some(opts.tty),
        host_config: Some(host_config),
        ..Default::default()
    };
    let created = d
        .create_container(
            Some(qp::CreateContainerOptions {
                name: if opts.name.trim().is_empty() {
                    None
                } else {
                    Some(opts.name.trim().to_string())
                },
                platform: String::new(),
            }),
            body,
        )
        .await?;
    d.start_container(&created.id, None::<qp::StartContainerOptions>)
        .await?;
    Ok(created.id)
}

/// Minimal shell-like splitting with single/double quotes.
pub fn shell_words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut has = false;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), '\\') => {
                if let Some(n) = chars.next() {
                    cur.push(n)
                }
            }
            (Some(_), c) => cur.push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                has = true
            }
            (None, '\\') => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                    has = true
                }
            }
            (None, c) if c.is_whitespace() => {
                if has || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            (None, c) => {
                cur.push(c);
                has = true
            }
        }
    }
    if has || !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Exposed ports declared by an image (e.g. ["80/tcp"]).
pub async fn image_exposed_ports(reference: String) -> Result<Vec<String>> {
    let i = inspect_image(reference).await?;
    let mut v: Vec<String> = i
        .config
        .and_then(|c| c.exposed_ports)
        .map(|m| m.into_iter().collect())
        .unwrap_or_default();
    v.sort();
    Ok(v)
}

// ───────────────────────────── Volumes ─────────────────────────────

#[derive(Debug, Clone)]
pub struct VolumeItem {
    pub name: String,
    pub driver: String,
    pub mountpoint: String,
    pub created: i64,
    pub size: Option<i64>,
    pub used_by: Vec<String>,
    #[allow(dead_code)]
    pub labels: HashMap<String, String>,
}

pub async fn list_volumes() -> Result<Vec<VolumeItem>> {
    let d = docker()?;
    let vols = d
        .list_volumes(None::<qp::ListVolumesOptions>)
        .await?
        .volumes
        .unwrap_or_default();
    let containers = list_containers().await.unwrap_or_default();
    // Sizes are only available from `system df` (may be slow; tolerate errors).
    let sizes: HashMap<String, i64> = match d.df(None::<qp::DataUsageOptions>).await {
        Ok(df) => {
            let mut m = HashMap::new();
            if let Some(items) = df.volume_usage.and_then(|u| u.items) {
                for it in items {
                    if let (Some(name), Some(size)) =
                        (it["Name"].as_str(), it["UsageData"]["Size"].as_i64())
                    {
                        m.insert(name.to_string(), size);
                    }
                }
            }
            m
        }
        Err(_) => HashMap::new(),
    };
    let mut out: Vec<VolumeItem> = vols
        .into_iter()
        .map(|v| {
            let used_by = containers
                .iter()
                .filter(|c| c.mounts.iter().any(|m| m == &v.name))
                .map(|c| c.name.clone())
                .collect();
            VolumeItem {
                size: sizes
                    .get(&v.name)
                    .copied()
                    .or_else(|| v.usage_data.as_ref().map(|u| u.size))
                    .filter(|s| *s >= 0),
                created: v
                    .created_at
                    .as_deref()
                    .map(crate::format::parse_date)
                    .unwrap_or(0),
                name: v.name,
                driver: v.driver,
                mountpoint: v.mountpoint,
                used_by,
                labels: v.labels,
            }
        })
        .collect();
    out.sort_by_key(|v| std::cmp::Reverse(v.created));
    Ok(out)
}

pub async fn create_volume(
    name: String,
    driver: String,
    labels: HashMap<String, String>,
) -> Result<String> {
    let v = docker()?
        .create_volume(VolumeCreateRequest {
            name: if name.is_empty() { None } else { Some(name) },
            driver: if driver.is_empty() {
                None
            } else {
                Some(driver)
            },
            labels: Some(labels),
            ..Default::default()
        })
        .await?;
    Ok(v.name)
}

pub async fn remove_volume(name: String) -> Result<()> {
    docker()?
        .remove_volume(&name, Some(qp::RemoveVolumeOptions { force: true }))
        .await?;
    Ok(())
}

pub async fn prune_volumes() -> Result<(usize, i64)> {
    let mut filters = HashMap::new();
    // Since Engine 23, only anonymous volumes are pruned unless all=true.
    filters.insert("all".to_string(), vec!["true".to_string()]);
    let d = docker()?;
    let r = match d
        .prune_volumes(Some(qp::PruneVolumesOptions {
            filters: Some(filters),
        }))
        .await
    {
        Ok(r) => r,
        Err(_) => d.prune_volumes(None::<qp::PruneVolumesOptions>).await?,
    };
    Ok((
        r.volumes_deleted.map(|v| v.len()).unwrap_or(0),
        r.space_reclaimed.unwrap_or(0),
    ))
}

pub async fn inspect_volume_json(name: String) -> Result<String> {
    let v = docker()?.inspect_volume(&name).await?;
    Ok(serde_json::to_string_pretty(&v)?)
}

// ───────────────────────────── Networks ─────────────────────────────

#[derive(Debug, Clone)]
pub struct NetworkItem {
    pub id: String,
    pub name: String,
    pub driver: String,
    #[allow(dead_code)]
    pub scope: String,
    pub subnet: String,
    pub gateway: String,
    pub internal: bool,
    #[allow(dead_code)]
    pub created: i64,
    pub containers: Vec<String>,
}

impl NetworkItem {
    pub fn is_builtin(&self) -> bool {
        matches!(self.name.as_str(), "bridge" | "host" | "none" | "podman")
    }
}

pub async fn list_networks() -> Result<Vec<NetworkItem>> {
    let d = docker()?;
    let nets = d.list_networks(None::<qp::ListNetworksOptions>).await?;
    let containers = d
        .list_containers(Some(qp::ListContainersOptions {
            all: true,
            ..Default::default()
        }))
        .await?;
    let mut out: Vec<NetworkItem> = nets
        .into_iter()
        .map(|n| {
            let name = n.name.unwrap_or_default();
            let net_id = n.id.clone().unwrap_or_default();
            let cfg = n
                .ipam
                .and_then(|i| i.config)
                .and_then(|c| c.into_iter().next());
            let members = containers
                .iter()
                .filter(|c| {
                    c.network_settings
                        .as_ref()
                        .and_then(|s| s.networks.as_ref())
                        .map(|m| {
                            m.contains_key(&name)
                                || (!net_id.is_empty()
                                    && m.values()
                                        .any(|e| e.network_id.as_deref() == Some(net_id.as_str())))
                        })
                        .unwrap_or(false)
                })
                .filter_map(|c| {
                    c.names
                        .as_ref()
                        .and_then(|n| n.first())
                        .map(|n| n.trim_start_matches('/').to_string())
                })
                .collect();
            NetworkItem {
                id: n.id.unwrap_or_default(),
                driver: n.driver.unwrap_or_default(),
                scope: n.scope.unwrap_or_default(),
                subnet: cfg
                    .as_ref()
                    .and_then(|c| c.subnet.clone())
                    .unwrap_or_default(),
                gateway: cfg
                    .as_ref()
                    .and_then(|c| c.gateway.clone())
                    .unwrap_or_default(),
                internal: n.internal.unwrap_or(false),
                created: n
                    .created
                    .as_deref()
                    .map(crate::format::parse_date)
                    .unwrap_or(0),
                containers: members,
                name,
            }
        })
        .collect();
    out.sort_by(|a, b| {
        b.is_builtin()
            .cmp(&a.is_builtin())
            .then(a.name.cmp(&b.name))
    });
    Ok(out)
}

pub async fn create_network(
    name: String,
    driver: String,
    subnet: String,
    gateway: String,
    internal: bool,
) -> Result<()> {
    let ipam = if subnet.is_empty() {
        None
    } else {
        Some(Ipam {
            config: Some(vec![IpamConfig {
                subnet: Some(subnet),
                gateway: if gateway.is_empty() {
                    None
                } else {
                    Some(gateway)
                },
                ..Default::default()
            }]),
            ..Default::default()
        })
    };
    docker()?
        .create_network(NetworkCreateRequest {
            name,
            driver: if driver.is_empty() {
                None
            } else {
                Some(driver)
            },
            internal: Some(internal),
            ipam,
            ..Default::default()
        })
        .await?;
    Ok(())
}

pub async fn remove_network(id: String) -> Result<()> {
    docker()?.remove_network(&id).await?;
    Ok(())
}

pub async fn prune_networks() -> Result<usize> {
    let r = docker()?
        .prune_networks(None::<qp::PruneNetworksOptions>)
        .await?;
    Ok(r.networks_deleted.map(|v| v.len()).unwrap_or(0))
}

pub async fn connect_network(network: String, container: String) -> Result<()> {
    docker()?
        .connect_network(
            &network,
            NetworkConnectRequest {
                container,
                ..Default::default()
            },
        )
        .await?;
    Ok(())
}

pub async fn disconnect_network(network: String, container: String) -> Result<()> {
    docker()?
        .disconnect_network(
            &network,
            NetworkDisconnectRequest {
                container,
                force: Some(true),
            },
        )
        .await?;
    Ok(())
}

pub async fn inspect_network_json(id: String) -> Result<String> {
    let v = docker()?
        .inspect_network(&id, None::<qp::InspectNetworkOptions>)
        .await?;
    Ok(serde_json::to_string_pretty(&v)?)
}

// ───────────────────────────── Build ─────────────────────────────

#[derive(Debug, Clone)]
pub enum BuildEvent {
    Line(String),
    Error(String),
    Done(Option<String>),
}

fn tar_directory(dir: &std::path::Path) -> Result<Vec<u8>> {
    let mut builder = tar::Builder::new(Vec::new());
    builder.follow_symlinks(false);
    let ignore = read_dockerignore(dir);
    add_dir(&mut builder, dir, dir, &ignore)?;
    Ok(builder.into_inner()?)
}

fn read_dockerignore(dir: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(dir.join(".dockerignore"))
        .map(|s| {
            s.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with('!'))
                .map(|l| l.trim_start_matches("./").trim_end_matches('/').to_string())
                .collect()
        })
        .unwrap_or_default()
}

fn ignored(rel: &str, patterns: &[String]) -> bool {
    patterns.iter().any(|p| {
        if let Some(suffix) = p.strip_prefix("**/") {
            rel == suffix || rel.ends_with(&format!("/{suffix}"))
        } else if let Some(ext) = p.strip_prefix("*") {
            !p.contains('/') && rel.ends_with(ext)
        } else {
            rel == p || rel.starts_with(&format!("{p}/"))
        }
    })
}

fn add_dir(
    b: &mut tar::Builder<Vec<u8>>,
    root: &std::path::Path,
    dir: &std::path::Path,
    ignore: &[String],
) -> Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let rel = path.strip_prefix(root)?.to_string_lossy().to_string();
        if ignored(&rel, ignore) {
            continue;
        }
        let ft = entry.file_type()?;
        if ft.is_dir() {
            b.append_dir(&rel, &path)?;
            add_dir(b, root, &path, ignore)?;
        } else {
            b.append_path_with_name(&path, &rel)?;
        }
    }
    Ok(())
}

pub fn build_image(
    context: std::path::PathBuf,
    dockerfile: String,
    tag: String,
    build_args: HashMap<String, String>,
    no_cache: bool,
    pull: bool,
) -> async_channel::Receiver<BuildEvent> {
    crate::runtime::channel(512, move |tx| async move {
        let res: Result<Option<String>> = async {
            let _ = tx
                .send(BuildEvent::Line(format!(
                    "Packing build context {}…\n",
                    context.display()
                )))
                .await;
            let ctx = context.clone();
            let tarball = tokio::task::spawn_blocking(move || tar_directory(&ctx)).await??;
            let _ = tx
                .send(BuildEvent::Line(format!(
                    "Sending {} to the engine\n",
                    crate::format::bytes(tarball.len() as i64)
                )))
                .await;
            let d = docker()?;
            let opts = qp::BuildImageOptions {
                dockerfile,
                t: if tag.is_empty() { None } else { Some(tag) },
                nocache: no_cache,
                pull: if pull { Some("true".into()) } else { None },
                rm: true,
                buildargs: Some(build_args),
                ..Default::default()
            };
            let mut s = d.build_image(opts, None, Some(bollard::body_full(tarball.into())));
            let mut image_id = None;
            while let Some(item) = s.next().await {
                let info = item?;
                if let Some(e) = info.error_detail.and_then(|e| e.message) {
                    return Err(anyhow!(e));
                }
                if let Some(id) = info.aux.and_then(|a| a.id) {
                    image_id = Some(id);
                }
                let line = info.stream.or(info.status);
                if let Some(line) = line
                    && tx.send(BuildEvent::Line(line)).await.is_err()
                {
                    return Ok(None);
                }
            }
            Ok(image_id)
        }
        .await;
        let _ = match res {
            Ok(id) => tx.send(BuildEvent::Done(id)).await,
            Err(e) => tx.send(BuildEvent::Error(e.to_string())).await,
        };
    })
}

pub async fn prune_build_cache() -> Result<i64> {
    let r = docker()?.prune_build(None::<qp::PruneBuildOptions>).await?;
    Ok(r.space_reclaimed.unwrap_or(0))
}

// ───────────────────────────── System ─────────────────────────────

#[derive(Debug, Clone, Default)]
pub struct DiskUsage {
    pub images: (i64, i64, i64),     // count, size, reclaimable
    pub containers: (i64, i64, i64), // count, size, reclaimable
    pub volumes: (i64, i64, i64),
    pub build_cache: (i64, i64, i64),
}

pub async fn disk_usage() -> Result<DiskUsage> {
    let d = docker()?;
    let mut du = DiskUsage::default();
    let df = d.df(None::<qp::DataUsageOptions>).await;
    let mut have_new_format = false;
    if let Ok(df) = &df {
        if let Some(u) = &df.image_usage {
            du.images = (
                u.total_count.unwrap_or(0),
                u.total_size.unwrap_or(0),
                u.reclaimable.unwrap_or(0),
            );
            have_new_format = true;
        }
        if let Some(u) = &df.container_usage {
            du.containers = (
                u.total_count.unwrap_or(0),
                u.total_size.unwrap_or(0),
                u.reclaimable.unwrap_or(0),
            );
        }
        if let Some(u) = &df.volume_usage {
            du.volumes = (
                u.total_count.unwrap_or(0),
                u.total_size.unwrap_or(0),
                u.reclaimable.unwrap_or(0),
            );
        }
        if let Some(u) = &df.build_cache_usage {
            du.build_cache = (
                u.total_count.unwrap_or(0),
                u.total_size.unwrap_or(0),
                u.reclaimable.unwrap_or(0),
            );
        }
    }
    if !have_new_format {
        // Older engines (and Podman) answer with the legacy layout; compute it.
        let images = list_images().await?;
        let mut seen = std::collections::HashSet::new();
        let (mut size, mut reclaim, mut count) = (0, 0, 0);
        for i in &images {
            if seen.insert(i.id.clone()) {
                count += 1;
                size += i.size;
                if !i.in_use {
                    reclaim += i.size;
                }
            }
        }
        du.images = (count, size, reclaim);
        let cs = d
            .list_containers(Some(qp::ListContainersOptions {
                all: true,
                size: true,
                ..Default::default()
            }))
            .await?;
        let csize: i64 = cs.iter().map(|c| c.size_rw.unwrap_or(0)).sum();
        let creclaim: i64 = cs
            .iter()
            .filter(|c| !matches!(c.state, Some(ContainerSummaryStateEnum::RUNNING)))
            .map(|c| c.size_rw.unwrap_or(0))
            .sum();
        du.containers = (cs.len() as i64, csize, creclaim);
        let vols = list_volumes().await?;
        let vsize: i64 = vols.iter().filter_map(|v| v.size).sum();
        let vreclaim: i64 = vols
            .iter()
            .filter(|v| v.used_by.is_empty())
            .filter_map(|v| v.size)
            .sum();
        du.volumes = (vols.len() as i64, vsize, vreclaim);
    }
    Ok(du)
}

/// `docker system prune` (optionally with all unused images and volumes).
pub async fn system_prune(all: bool, volumes: bool) -> Result<i64> {
    let mut total = prune_containers().await.unwrap_or(0);
    let _ = prune_networks().await;
    total += prune_images(all).await.map(|r| r.1).unwrap_or(0);
    if volumes {
        total += prune_volumes().await.map(|r| r.1).unwrap_or(0);
    }
    total += prune_build_cache().await.unwrap_or(0);
    Ok(total)
}

#[derive(Debug, Clone)]
pub struct EngineEvent {
    pub kind: String,
    pub action: String,
    pub id: String,
    pub name: String,
    pub time: i64,
    pub attributes: HashMap<String, String>,
}

pub fn stream_events() -> async_channel::Receiver<Result<EngineEvent, String>> {
    crate::runtime::channel(256, move |tx| async move {
        let d = match docker() {
            Ok(d) => d,
            Err(e) => {
                let _ = tx.send(Err(e.to_string())).await;
                return;
            }
        };
        let mut s = d.events(None::<qp::EventsOptions>);
        while let Some(item) = s.next().await {
            let ev = item
                .map(|e| {
                    let actor = e.actor.unwrap_or_default();
                    let attributes = actor.attributes.unwrap_or_default();
                    EngineEvent {
                        kind: enum_str(&e.typ),
                        action: e.action.unwrap_or_default(),
                        id: actor.id.unwrap_or_default(),
                        name: attributes.get("name").cloned().unwrap_or_default(),
                        time: e.time.unwrap_or(0),
                        attributes,
                    }
                })
                .map_err(|e| e.to_string());
            let stop = ev.is_err();
            if tx.send(ev).await.is_err() || stop {
                return;
            }
        }
        let _ = tx.send(Err("event stream closed".into())).await;
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words() {
        assert_eq!(
            shell_words("sh -c 'echo hi there'"),
            vec!["sh", "-c", "echo hi there"]
        );
        assert_eq!(shell_words(r#"a "b c" d\ e"#), vec!["a", "b c", "d e"]);
        assert_eq!(shell_words("  "), Vec::<String>::new());
    }

    #[test]
    fn references() {
        assert_eq!(split_reference("nginx"), ("nginx".into(), "latest".into()));
        assert_eq!(
            split_reference("nginx:1.27"),
            ("nginx".into(), "1.27".into())
        );
        assert_eq!(
            split_reference("localhost:5000/app"),
            ("localhost:5000/app".into(), "latest".into())
        );
        assert_eq!(
            split_reference("localhost:5000/app:v2"),
            ("localhost:5000/app".into(), "v2".into())
        );
    }

    #[test]
    fn dockerignore() {
        let p = vec![
            "target".to_string(),
            "**/node_modules".to_string(),
            "*.log".to_string(),
        ];
        assert!(ignored("target", &p));
        assert!(ignored("target/debug/x", &p));
        assert!(ignored("web/node_modules", &p));
        assert!(ignored("debug.log", &p));
        assert!(!ignored("src/main.rs", &p));
    }
}

/// Integration tests against a live engine. Run with:
/// `DOCKER_HOST=unix:///path/to.sock cargo test -- --ignored --test-threads=1`
#[cfg(test)]
mod live {
    use super::*;

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    async fn connect() {
        let req = crate::engine::ConnectionRequest {
            mode: "auto".into(),
            context: String::new(),
            host: String::new(),
        };
        crate::engine::connect(req).await.expect("engine reachable");
    }

    #[test]
    #[ignore]
    fn lists_everything() {
        rt().block_on(async {
            connect().await;
            assert!(!list_containers().await.unwrap().is_empty());
            assert!(!list_images().await.unwrap().is_empty());
            list_volumes().await.unwrap();
            assert!(!list_networks().await.unwrap().is_empty());
            let du = disk_usage().await.unwrap();
            assert!(du.images.1 > 0);
        });
    }

    #[test]
    #[ignore]
    fn run_exec_files_and_remove() {
        rt().block_on(async {
            connect().await;
            let opts = RunOptions {
                image: "docker.io/library/alpine:latest".into(),
                name: "baleine-it".into(),
                env: vec![("HELLO".into(), "world".into())],
                ports: vec![("18081".into(), "80".into(), "tcp".into())],
                command: "sh -c 'echo started; sleep 600'".into(),
                memory_mb: 64,
                ..Default::default()
            };
            let _ = container_action("baleine-it".into(), ContainerAction::Remove).await;
            let id = run_container(opts).await.unwrap();
            let c = list_containers()
                .await
                .unwrap()
                .into_iter()
                .find(|c| c.id == id)
                .unwrap();
            assert!(c.is_running());
            assert_eq!(c.ports[0].public, Some(18081));
            let (out, _) = exec_capture(
                id.clone(),
                vec!["sh".into(), "-c".into(), "echo $HELLO".into()],
            )
            .await
            .unwrap();
            assert_eq!(out.trim(), "world");
            let entries = list_dir(id.clone(), "/etc".into()).await.unwrap();
            assert!(entries.iter().any(|e| e.name == "hostname"));
            upload_file(
                id.clone(),
                "/tmp".into(),
                "x.txt".into(),
                b"hi there".to_vec(),
            )
            .await
            .unwrap();
            let tar = download_path(id.clone(), "/tmp/x.txt".into())
                .await
                .unwrap();
            assert_eq!(first_file_from_tar(&tar).unwrap(), b"hi there");
            // Logs
            let rx = stream_logs(id.clone(), 10, false, false);
            let mut text = String::new();
            while let Ok(c) = rx.recv().await {
                match c {
                    OutputChunk::Stdout(b) => text.push_str(&String::from_utf8_lossy(&b)),
                    OutputChunk::End => break,
                    _ => {}
                }
            }
            assert!(text.contains("started"), "logs: {text:?}");
            // Interactive exec
            let s = exec_session(id.clone(), vec!["sh".into()], true, 80, 24);
            s.input
                .send(ExecInput::Data(b"echo ma$((40+2))rk\nexit\n".to_vec()))
                .await
                .unwrap();
            let mut out = String::new();
            while let Ok(c) = s.output.recv().await {
                match c {
                    OutputChunk::Stdout(b) | OutputChunk::Stderr(b) => {
                        out.push_str(&String::from_utf8_lossy(&b))
                    }
                    _ => break,
                }
            }
            assert!(out.contains("ma42rk"), "exec output: {out:?}");
            let stats = stats_snapshot(vec![id.clone()]).await.unwrap();
            assert!(stats.get(&id).map(|s| s.mem_usage > 0).unwrap_or(false));
            container_action(id.clone(), ContainerAction::Pause)
                .await
                .unwrap();
            container_action(id.clone(), ContainerAction::Unpause)
                .await
                .unwrap();
            container_action(id, ContainerAction::Remove).await.unwrap();
        });
    }

    #[test]
    #[ignore]
    fn build_tag_and_remove() {
        rt().block_on(async {
            connect().await;
            let dir = std::env::temp_dir().join("baleine-build-test");
            let _ = std::fs::create_dir_all(dir.join("ignored"));
            std::fs::write(dir.join("Dockerfile"), "FROM docker.io/library/alpine:latest\nARG MSG=x\nCOPY hello.txt /hello.txt\nRUN echo $MSG > /msg\n").unwrap();
            std::fs::write(dir.join("hello.txt"), "hello").unwrap();
            std::fs::write(dir.join(".dockerignore"), "ignored\n").unwrap();
            let mut args = HashMap::new();
            args.insert("MSG".to_string(), "built".to_string());
            let rx = build_image(dir, "Dockerfile".into(), "baleine-test:1".into(), args, false, false);
            let mut ok = false;
            while let Ok(ev) = rx.recv().await {
                match ev {
                    BuildEvent::Done(_) => {
                        ok = true;
                        break;
                    }
                    BuildEvent::Error(e) => panic!("build failed: {e}"),
                    BuildEvent::Line(_) => {}
                }
            }
            assert!(ok);
            tag_image("baleine-test:1".into(), "baleine-test".into(), "2".into()).await.unwrap();
            let imgs = list_images().await.unwrap();
            assert!(imgs.iter().any(|i| i.repo.ends_with("baleine-test") && i.tag == "2"));
            let hist = image_history("baleine-test:1".into()).await.unwrap();
            assert!(!hist.is_empty());
            let path = std::env::temp_dir().join("baleine-test.tar");
            assert!(save_image("baleine-test:1".into(), path.clone()).await.unwrap() > 0);
            remove_image("baleine-test:2".into(), false).await.unwrap();
            remove_image("baleine-test:1".into(), true).await.unwrap();
            load_image(path).await.unwrap();
            remove_image("baleine-test:1".into(), true).await.unwrap();
        });
    }

    #[test]
    #[ignore]
    fn volumes_and_networks() {
        rt().block_on(async {
            connect().await;
            let v = create_volume("baleine-vol".into(), String::new(), Default::default())
                .await
                .unwrap();
            assert!(list_volumes().await.unwrap().iter().any(|x| x.name == v));
            inspect_volume_json(v.clone()).await.unwrap();
            remove_volume(v).await.unwrap();
            create_network(
                "baleine-net".into(),
                "bridge".into(),
                "172.31.99.0/24".into(),
                String::new(),
                false,
            )
            .await
            .unwrap();
            let nets = list_networks().await.unwrap();
            let n = nets.iter().find(|n| n.name == "baleine-net").unwrap();
            assert_eq!(n.subnet, "172.31.99.0/24");
            connect_network("baleine-net".into(), "sleeper".into())
                .await
                .unwrap();
            let nets = list_networks().await.unwrap();
            assert!(
                nets.iter()
                    .find(|n| n.name == "baleine-net")
                    .unwrap()
                    .containers
                    .contains(&"sleeper".to_string())
            );
            disconnect_network("baleine-net".into(), "sleeper".into())
                .await
                .unwrap();
            remove_network(n.id.clone()).await.unwrap();
        });
    }

    #[test]
    #[ignore]
    fn search_and_pull() {
        rt().block_on(async {
            connect().await;
            let r = search_images("busybox".into()).await.unwrap();
            assert!(!r.is_empty());
            let rx = pull_image("docker.io/library/busybox:latest".into());
            let mut done = false;
            while let Ok(p) = rx.recv().await {
                match p {
                    Progress::Done => {
                        done = true;
                        break;
                    }
                    Progress::Error(e) => panic!("{e}"),
                    _ => {}
                }
            }
            assert!(done);
            remove_image("docker.io/library/busybox:latest".into(), true)
                .await
                .unwrap();
        });
    }
}
