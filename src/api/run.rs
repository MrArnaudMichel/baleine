//! Creating and starting new containers.

use super::*;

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

pub(super) async fn image_exists(d: &bollard::Docker, image: &str) -> bool {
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
