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
    pub hostname: String,
    pub user: String,
    pub workdir: String,
    pub labels: Vec<(String, String)>,
    pub cap_add: Vec<String>,
    pub cap_drop: Vec<String>,
    /// Health check command, run with the shell (`CMD-SHELL`); empty: the image's.
    pub health_cmd: String,
    /// Seconds between health checks (0: the engine default, 30 s).
    pub health_interval: u64,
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
            .or_insert(None)
            .get_or_insert_with(Vec::new)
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
        cap_add: non_empty(clean(&opts.cap_add)),
        cap_drop: non_empty(clean(&opts.cap_drop)),
        ..Default::default()
    };
    let labels: HashMap<String, String> = opts
        .labels
        .iter()
        .filter(|(k, _)| !k.trim().is_empty())
        .map(|(k, v)| (k.trim().to_string(), v.clone()))
        .collect();
    let healthcheck = (!opts.health_cmd.trim().is_empty()).then(|| HealthConfig {
        test: Some(vec!["CMD-SHELL".into(), opts.health_cmd.trim().to_string()]),
        interval: (opts.health_interval > 0).then(|| opts.health_interval as i64 * 1_000_000_000),
        ..Default::default()
    });
    let text = |s: &str| (!s.trim().is_empty()).then(|| s.trim().to_string());
    let body = ContainerCreateBody {
        image: Some(opts.image.clone()),
        env: Some(env),
        cmd,
        exposed_ports: Some(exposed),
        tty: Some(opts.tty),
        open_stdin: Some(opts.tty),
        host_config: Some(host_config),
        hostname: text(&opts.hostname),
        user: text(&opts.user),
        working_dir: text(&opts.workdir),
        labels: (!labels.is_empty()).then_some(labels),
        healthcheck,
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

fn clean(v: &[String]) -> Vec<String> {
    v.iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn non_empty(v: Vec<String>) -> Option<Vec<String>> {
    (!v.is_empty()).then_some(v)
}

/// Labels set by the engine or by Compose, not by the user: left out when
/// a container is edited or exported.
fn is_managed_label(key: &str) -> bool {
    key.starts_with("com.docker.compose.")
        || key.starts_with("io.podman.")
        || key.starts_with("org.opencontainers.")
        || key.starts_with("io.containers.")
}

/// The options a container was created with, as the run dialog shows them:
/// values inherited from its image (environment, command, labels, user,
/// working directory) are left out, so that they keep following the image.
pub async fn options_from_container(id: String) -> Result<RunOptions> {
    let c = inspect_container(id).await?;
    let config = c.config.clone().unwrap_or_default();
    let host = c.host_config.clone().unwrap_or_default();
    let image_ref = config.image.clone().unwrap_or_default();
    let image = inspect_image(image_ref.clone())
        .await
        .ok()
        .and_then(|i| i.config)
        .unwrap_or_default();

    let image_env = image.env.clone().unwrap_or_default();
    let hostname = config.hostname.clone().unwrap_or_default();
    // Variables the engine adds by itself (Podman: container, HOSTNAME,
    // HOME; Docker: TERM with a TTY).
    let added_by_engine = |e: &str| {
        matches!(e, "container=podman" | "container=oci" | "HOME=/root")
            || e == format!("HOSTNAME={hostname}")
            || (config.tty == Some(true) && e == "TERM=xterm")
    };
    let env = config
        .env
        .clone()
        .unwrap_or_default()
        .into_iter()
        .filter(|e| !image_env.contains(e) && !added_by_engine(e))
        .map(|e| match e.split_once('=') {
            Some((k, v)) => (k.to_string(), v.to_string()),
            None => (e, String::new()),
        })
        .collect();

    let mut ports = Vec::new();
    for (key, bindings) in host.port_bindings.clone().unwrap_or_default() {
        let (port, proto) = key.split_once('/').unwrap_or((&key, "tcp"));
        for b in bindings.unwrap_or_default() {
            ports.push((
                b.host_port.unwrap_or_default(),
                port.to_string(),
                proto.to_string(),
            ));
        }
    }
    ports.sort();

    let mut volumes: Vec<(String, String, bool)> = host
        .binds
        .clone()
        .unwrap_or_default()
        .iter()
        .filter_map(|b| {
            let mut parts = b.splitn(3, ':');
            let src = parts.next()?.to_string();
            let dst = parts.next()?.to_string();
            let ro = parts
                .next()
                .is_some_and(|o| o.split(',').any(|o| o == "ro"));
            Some((src, dst, ro))
        })
        .collect();
    // Named volumes given with --mount or by Compose are not in Binds.
    for m in c.mounts.clone().unwrap_or_default() {
        let is_volume = m.typ.as_ref().map(|t| t.to_string()) == Some("volume".into());
        if let (true, Some(name), Some(dst)) = (is_volume, m.name, m.destination)
            && !volumes.iter().any(|(_, d, _)| *d == dst)
        {
            volumes.push((name, dst, m.rw == Some(false)));
        }
    }

    let image_cmd = image.cmd.clone().unwrap_or_default();
    let cmd = config.cmd.clone().unwrap_or_default();
    let command = if cmd.is_empty() || cmd == image_cmd {
        String::new()
    } else {
        cmd.iter()
            .map(|w| quote_word(w))
            .collect::<Vec<_>>()
            .join(" ")
    };

    let image_labels = image.labels.clone().unwrap_or_default();
    let mut labels: Vec<(String, String)> = config
        .labels
        .clone()
        .unwrap_or_default()
        .into_iter()
        .filter(|(k, v)| image_labels.get(k) != Some(v) && !is_managed_label(k))
        .collect();
    labels.sort();

    let (health_cmd, health_interval) = match (&config.healthcheck, &image.healthcheck) {
        (Some(h), image_h) if Some(h) != image_h.as_ref() => {
            let test = h.test.clone().unwrap_or_default();
            let cmd = match test.first().map(String::as_str) {
                Some("CMD-SHELL") => test.get(1).cloned().unwrap_or_default(),
                Some("CMD") => test[1..]
                    .iter()
                    .map(|w| quote_word(w))
                    .collect::<Vec<_>>()
                    .join(" "),
                _ => String::new(),
            };
            (cmd, h.interval.unwrap_or(0).max(0) as u64 / 1_000_000_000)
        }
        _ => (String::new(), 0),
    };

    let network = host
        .network_mode
        .clone()
        .filter(|n| !matches!(n.as_str(), "default" | "bridge" | ""))
        .unwrap_or_default();
    let restart = host
        .restart_policy
        .as_ref()
        .and_then(|r| r.name.as_ref())
        .map(|n| n.to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "no".into());
    let differs = |v: &Option<String>, i: &Option<String>| {
        v.clone()
            .filter(|s| !s.is_empty() && v != i)
            .unwrap_or_default()
    };
    Ok(RunOptions {
        image: image_ref,
        name: c
            .name
            .unwrap_or_default()
            .trim_start_matches('/')
            .to_string(),
        ports,
        volumes,
        env,
        command,
        restart,
        auto_remove: host.auto_remove.unwrap_or(false),
        tty: config.tty.unwrap_or(false),
        network,
        memory_mb: host.memory.unwrap_or(0) / (1024 * 1024),
        cpus: host.nano_cpus.unwrap_or(0) as f64 / 1e9,
        privileged: host.privileged.unwrap_or(false),
        // Docker sets the hostname to the short id when none is given.
        hostname: config
            .hostname
            .clone()
            .filter(|h| !c.id.as_deref().unwrap_or_default().starts_with(h.as_str()))
            .unwrap_or_default(),
        user: differs(&config.user, &image.user),
        workdir: differs(&config.working_dir, &image.working_dir),
        labels,
        cap_add: host.cap_add.clone().unwrap_or_default(),
        cap_drop: host.cap_drop.clone().unwrap_or_default(),
        health_cmd,
        health_interval,
    })
}

/// Replace container `id` by a new one created from `opts`. The old
/// container is kept, renamed and stopped, until the new one runs; if that
/// fails, it gets its name back and is started again.
pub async fn recreate_container(id: String, opts: RunOptions) -> Result<String> {
    let old = inspect_container(id.clone()).await?;
    let was_running = old.state.as_ref().and_then(|s| s.running).unwrap_or(false);
    let old_name = old
        .name
        .unwrap_or_default()
        .trim_start_matches('/')
        .to_string();
    let backup = format!("{old_name}-baleine-old-{}", crate::format::now());
    if was_running {
        container_action(id.clone(), ContainerAction::Stop).await?;
    }
    rename_container(id.clone(), backup).await?;
    let mut opts = opts;
    if opts.name.trim().is_empty() {
        opts.name = old_name.clone();
    }
    match run_container(opts).await {
        Ok(new_id) => {
            container_action(id, ContainerAction::Remove).await?;
            Ok(new_id)
        }
        Err(e) => {
            // Put the old container back as it was.
            let _ = rename_container(id.clone(), old_name).await;
            if was_running {
                let _ = container_action(id, ContainerAction::Start).await;
            }
            Err(e.context("the new container could not be started; the old one was restored"))
        }
    }
}

/// Quote a word for a POSIX shell, only when needed.
pub fn quote_word(w: &str) -> String {
    if !w.is_empty()
        && w.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:=,@%+".contains(c))
    {
        w.to_string()
    } else {
        format!("'{}'", w.replace('\'', "'\\''"))
    }
}

/// The `docker run` command creating the same container.
pub fn to_run_command(o: &RunOptions) -> String {
    let mut a: Vec<String> = vec!["docker".into(), "run".into(), "-d".into()];
    let mut opt = |flag: &str, value: &str| {
        a.push(flag.into());
        a.push(quote_word(value));
    };
    if !o.name.is_empty() {
        opt("--name", &o.name);
    }
    for (h, c, p) in &o.ports {
        let spec = match (h.is_empty(), p.as_str()) {
            (true, "tcp" | "") => c.clone(),
            (true, p) => format!("{c}/{p}"),
            (false, "tcp" | "") => format!("{h}:{c}"),
            (false, p) => format!("{h}:{c}/{p}"),
        };
        opt("-p", &spec);
    }
    for (h, c, ro) in &o.volumes {
        opt("-v", &format!("{h}:{c}{}", if *ro { ":ro" } else { "" }));
    }
    for (k, v) in &o.env {
        opt("-e", &format!("{k}={v}"));
    }
    for (k, v) in &o.labels {
        opt("--label", &format!("{k}={v}"));
    }
    if !matches!(o.restart.as_str(), "" | "no") {
        opt("--restart", &o.restart);
    }
    if !o.network.is_empty() {
        opt("--network", &o.network);
    }
    if !o.hostname.is_empty() {
        opt("--hostname", &o.hostname);
    }
    if !o.user.is_empty() {
        opt("--user", &o.user);
    }
    if !o.workdir.is_empty() {
        opt("--workdir", &o.workdir);
    }
    if o.memory_mb > 0 {
        opt("--memory", &format!("{}m", o.memory_mb));
    }
    if o.cpus > 0.0 {
        opt("--cpus", &format!("{}", o.cpus));
    }
    for c in &o.cap_add {
        opt("--cap-add", c);
    }
    for c in &o.cap_drop {
        opt("--cap-drop", c);
    }
    if !o.health_cmd.is_empty() {
        opt("--health-cmd", &o.health_cmd);
        if o.health_interval > 0 {
            opt("--health-interval", &format!("{}s", o.health_interval));
        }
    }
    if o.auto_remove {
        a.push("--rm".into());
    }
    if o.tty {
        a.push("-it".into());
    }
    if o.privileged {
        a.push("--privileged".into());
    }
    a.push(quote_word(&o.image));
    if !o.command.is_empty() {
        a.push(o.command.clone());
    }
    a.join(" ")
}

/// A YAML scalar, quoted when it could be read as something else.
fn yaml(s: &str) -> String {
    // Colons are fine in plain scalars when no space follows; a leading
    // digit is quoted, as "8080:80" would be a base 60 number in YAML 1.1.
    let plain = !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./@:".contains(c))
        && !s.ends_with(':')
        && !s
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_digit() || c == '-' || c == '.')
        && !matches!(
            s.to_lowercase().as_str(),
            "true" | "false" | "yes" | "no" | "on" | "off" | "null" | "y" | "n"
        );
    if plain {
        s.to_string()
    } else {
        format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

/// A compose file with one service creating the same container.
pub fn to_compose(o: &RunOptions) -> String {
    let service = if o.name.is_empty() {
        o.image
            .rsplit('/')
            .next()
            .and_then(|s| s.split([':', '@']).next())
            .unwrap_or("app")
            .to_string()
    } else {
        o.name.clone()
    };
    let mut y = format!(
        "services:\n  {}:\n    image: {}\n",
        yaml(&service),
        yaml(&o.image)
    );
    let mut line = |s: String| {
        y.push_str(&s);
        y.push('\n');
    };
    if !o.name.is_empty() {
        line(format!("    container_name: {}", yaml(&o.name)));
    }
    if !o.command.is_empty() {
        let words: Vec<String> = shell_words(&o.command).iter().map(|w| yaml(w)).collect();
        line(format!("    command: [{}]", words.join(", ")));
    }
    let list = |line: &mut dyn FnMut(String), key: &str, items: Vec<String>| {
        if !items.is_empty() {
            line(format!("    {key}:"));
            for i in items {
                line(format!("      - {}", yaml(&i)));
            }
        }
    };
    list(
        &mut line,
        "ports",
        o.ports
            .iter()
            .map(|(h, c, p)| {
                let proto = if matches!(p.as_str(), "" | "tcp") {
                    String::new()
                } else {
                    format!("/{p}")
                };
                if h.is_empty() {
                    format!("{c}{proto}")
                } else {
                    format!("{h}:{c}{proto}")
                }
            })
            .collect(),
    );
    list(
        &mut line,
        "volumes",
        o.volumes
            .iter()
            .map(|(h, c, ro)| format!("{h}:{c}{}", if *ro { ":ro" } else { "" }))
            .collect(),
    );
    if !o.env.is_empty() {
        line("    environment:".into());
        for (k, v) in &o.env {
            line(format!("      {}: {}", yaml(k), yaml(v)));
        }
    }
    if !o.labels.is_empty() {
        line("    labels:".into());
        for (k, v) in &o.labels {
            line(format!("      {}: {}", yaml(k), yaml(v)));
        }
    }
    if !matches!(o.restart.as_str(), "" | "no") {
        line(format!("    restart: {}", yaml(&o.restart)));
    }
    if !o.network.is_empty() && !matches!(o.network.as_str(), "host" | "none") {
        line(format!("    networks: [{}]", yaml(&o.network)));
    } else if !o.network.is_empty() {
        line(format!("    network_mode: {}", yaml(&o.network)));
    }
    for (key, value) in [
        ("hostname", &o.hostname),
        ("user", &o.user),
        ("working_dir", &o.workdir),
    ] {
        if !value.is_empty() {
            line(format!("    {key}: {}", yaml(value)));
        }
    }
    if o.memory_mb > 0 {
        line(format!("    mem_limit: {}m", o.memory_mb));
    }
    if o.cpus > 0.0 {
        line(format!("    cpus: {}", o.cpus));
    }
    list(&mut line, "cap_add", o.cap_add.clone());
    list(&mut line, "cap_drop", o.cap_drop.clone());
    if !o.health_cmd.is_empty() {
        line("    healthcheck:".into());
        line(format!(
            "      test: [\"CMD-SHELL\", {}]",
            yaml(&o.health_cmd)
        ));
        if o.health_interval > 0 {
            line(format!("      interval: {}s", o.health_interval));
        }
    }
    if o.tty {
        line("    tty: true".into());
        line("    stdin_open: true".into());
    }
    if o.privileged {
        line("    privileged: true".into());
    }
    if !o.network.is_empty() && !matches!(o.network.as_str(), "host" | "none") {
        y.push_str(&format!(
            "\nnetworks:\n  {}:\n    external: true\n",
            yaml(&o.network)
        ));
    }
    y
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

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> RunOptions {
        RunOptions {
            image: "docker.io/library/nginx:1.27".into(),
            name: "web".into(),
            ports: vec![
                ("8080".into(), "80".into(), "tcp".into()),
                ("".into(), "53".into(), "udp".into()),
            ],
            volumes: vec![("/srv/www".into(), "/usr/share/nginx/html".into(), true)],
            env: vec![("GREETING".into(), "hello world".into())],
            command: "nginx -g 'daemon off;'".into(),
            restart: "unless-stopped".into(),
            memory_mb: 256,
            cap_drop: vec!["ALL".into()],
            health_cmd: "curl -f http://localhost/".into(),
            health_interval: 10,
            labels: vec![("tier".into(), "front".into())],
            ..Default::default()
        }
    }

    #[test]
    fn run_command() {
        let c = to_run_command(&sample());
        assert_eq!(
            c,
            "docker run -d --name web -p 8080:80 -p 53/udp -v /srv/www:/usr/share/nginx/html:ro \
             -e 'GREETING=hello world' --label tier=front --restart unless-stopped --memory 256m \
             --cap-drop ALL --health-cmd 'curl -f http://localhost/' --health-interval 10s \
             docker.io/library/nginx:1.27 nginx -g 'daemon off;'"
        );
        // The command splits back into the same words.
        let words = shell_words(&c);
        assert!(
            words.iter().any(|w| w == "GREETING=hello world"),
            "{words:?}"
        );
        assert_eq!(words.last().map(String::as_str), Some("daemon off;"));
    }

    #[test]
    fn compose() {
        let y = to_compose(&sample());
        assert!(
            y.starts_with("services:\n  web:\n    image: docker.io/library/nginx:1.27\n"),
            "{y}"
        );
        assert!(
            y.contains("      - \"8080:80\"\n      - \"53/udp\"\n"),
            "{y}"
        );
        assert!(y.contains("      GREETING: \"hello world\"\n"), "{y}");
        assert!(
            y.contains("    command: [nginx, \"-g\", \"daemon off;\"]\n"),
            "{y}"
        );
        assert!(y.contains("    restart: unless-stopped\n"), "{y}");
        assert!(
            y.contains("      test: [\"CMD-SHELL\", \"curl -f http://localhost/\"]\n"),
            "{y}"
        );
        assert_eq!(yaml("yes"), "\"yes\"");
        assert_eq!(yaml("8080"), "\"8080\"");
        assert_eq!(yaml("a\"b"), "\"a\\\"b\"");
    }
}
