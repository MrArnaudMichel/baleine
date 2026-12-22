//! Containers: list, actions, inspect, logs.

use super::*;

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

pub(super) fn to_container(c: ContainerSummary) -> Container {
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
        status: clean_status(&c.status.unwrap_or_default()),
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

pub async fn list_containers() -> Result<Vec<Container>> {
    let list = docker()?
        .list_containers(Some(qp::ListContainersOptions {
            all: true,
            ..Default::default()
        }))
        .await?;
    let mut v: Vec<Container> = list
        .into_iter()
        .map(to_container)
        .filter(|c| !c.labels.contains_key(super::volumes::HELPER_LABEL))
        .collect();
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

/// Podman reports containers that never ran, or whose time it lost, as
/// "Exited (0) 292 years ago" (the zero time of Go): drop the age then.
fn clean_status(status: &str) -> String {
    if let Some(i) = status.rfind(" years ago") {
        let head = &status[..i];
        let n_start = head.rfind(' ').map(|j| j + 1).unwrap_or(0);
        if head[n_start..].parse::<u32>().is_ok_and(|n| n >= 100) {
            return head[..n_start].trim_end().to_string();
        }
    }
    status.to_string()
}

#[cfg(test)]
mod tests {
    use super::clean_status;

    #[test]
    fn status_without_bogus_age() {
        assert_eq!(clean_status("Exited (0) 292 years ago"), "Exited (0)");
        assert_eq!(clean_status("Exited (1) 3 years ago"), "Exited (1) 3 years ago");
        assert_eq!(clean_status("Up 5 minutes"), "Up 5 minutes");
    }
}
