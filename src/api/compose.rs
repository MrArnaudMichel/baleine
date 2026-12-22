//! Compose projects: `up`, `down`, `pull`… run by the Compose command line
//! of the host (`docker compose`, `docker-compose` or `podman compose`), on the
//! engine Baleine is connected to.

use super::*;
use crate::engine::{HostOutput, shell_quote};

/// A Compose project, from its file or from the labels of its containers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposeProject {
    pub name: String,
    /// The compose files, in order (`-f`).
    pub files: Vec<String>,
    pub working_dir: String,
}

impl ComposeProject {
    /// A project for a compose file chosen by the user; its name is the one
    /// Compose would give it (the directory name).
    pub fn from_file(path: &std::path::Path) -> Self {
        let dir = path.parent().unwrap_or(std::path::Path::new("/"));
        let name = dir
            .file_name()
            .map(|n| normalize_name(&n.to_string_lossy()))
            .unwrap_or_else(|| "project".into());
        Self {
            name,
            files: vec![path.to_string_lossy().into_owned()],
            working_dir: dir.to_string_lossy().into_owned(),
        }
    }

    /// The project of a container started by Compose, if its labels say
    /// where its files are.
    pub fn from_labels(labels: &HashMap<String, String>) -> Option<Self> {
        let name = labels.get("com.docker.compose.project")?.clone();
        let working_dir = labels
            .get("com.docker.compose.project.working_dir")
            .cloned()
            .unwrap_or_default();
        let files: Vec<String> = labels
            .get("com.docker.compose.project.config_files")
            .map(|f| {
                f.split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        if files.is_empty() && working_dir.is_empty() {
            return None;
        }
        Some(Self {
            name,
            files,
            working_dir,
        })
    }

    pub fn main_file(&self) -> Option<std::path::PathBuf> {
        if let Some(f) = self.files.first() {
            let p = std::path::Path::new(f);
            return Some(if p.is_absolute() {
                p.to_path_buf()
            } else {
                std::path::Path::new(&self.working_dir).join(p)
            });
        }
        [
            "compose.yaml",
            "compose.yml",
            "docker-compose.yaml",
            "docker-compose.yml",
        ]
        .iter()
        .map(|f| std::path::Path::new(&self.working_dir).join(f))
        .find(|p| p.exists())
    }
}

/// Compose project names: lower case letters, digits, dashes and underscores.
fn normalize_name(s: &str) -> String {
    let n: String = s
        .to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    if n.is_empty() { "project".into() } else { n }
}

/// The shell command running `compose <args>` for `project` with the first
/// Compose implementation found on the host.
pub fn command(project: &ComposeProject, args: &[&str], podman: bool) -> String {
    let mut opts = format!("-p {}", shell_quote(&project.name));
    for f in &project.files {
        opts.push_str(&format!(" -f {}", shell_quote(f)));
    }
    let args: Vec<String> = args.iter().map(|a| shell_quote(a)).collect();
    let tail = format!("{opts} {}", args.join(" "));
    let docker = format!(
        "if docker compose version >/dev/null 2>&1; then docker compose {tail}; \
         elif command -v docker-compose >/dev/null 2>&1; then docker-compose {tail}; "
    );
    let podman_cmd = format!(
        "if command -v podman >/dev/null 2>&1 && podman compose version >/dev/null 2>&1; then podman compose {tail}; \
         elif command -v podman-compose >/dev/null 2>&1; then podman-compose {tail}; "
    );
    // With Podman, prefer its own wrapper; otherwise Docker's plugin.
    let (first, second) = if podman {
        (&podman_cmd, &docker)
    } else {
        (&docker, &podman_cmd)
    };
    let first = first.trim_end_matches("; ").to_string();
    let second = second.replacen("if ", "elif ", 1);
    let dir = if project.working_dir.is_empty() {
        String::new()
    } else {
        format!("cd {} && ", shell_quote(&project.working_dir))
    };
    format!(
        "{dir}{first}; {second} else echo 'No Compose command found: install the Docker Compose plugin or podman-compose.' >&2; exit 127; fi"
    )
}

/// Run `compose <args>` for `project` and stream its output.
pub fn run(
    project: &ComposeProject,
    args: &[&str],
    podman: bool,
) -> async_channel::Receiver<HostOutput> {
    let mut env = Vec::new();
    if let Some(host) = crate::engine::current_host() {
        // Same engine as Baleine. A bare socket path needs the unix:// scheme.
        let host = if host.starts_with('/') {
            format!("unix://{host}")
        } else {
            host
        };
        env.push(("DOCKER_HOST".to_string(), host));
    }
    crate::engine::host_stream(command(project, args, podman), env)
}

/// Read a compose file (for display).
pub async fn read_file(path: std::path::PathBuf) -> Result<String> {
    Ok(tokio::fs::read_to_string(&path).await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects() {
        let p = ComposeProject::from_file(std::path::Path::new("/home/me/My App/compose.yaml"));
        assert_eq!(p.name, "myapp");
        assert_eq!(p.working_dir, "/home/me/My App");
        let labels: HashMap<String, String> = [
            ("com.docker.compose.project", "web"),
            ("com.docker.compose.project.working_dir", "/srv/web"),
            (
                "com.docker.compose.project.config_files",
                "/srv/web/compose.yaml,/srv/web/dev.yaml",
            ),
        ]
        .into_iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
        let p = ComposeProject::from_labels(&labels).unwrap();
        assert_eq!(p.files.len(), 2);
        let cmd = command(&p, &["up", "-d"], false);
        assert!(
            cmd.starts_with("cd '/srv/web' && if docker compose version"),
            "{cmd}"
        );
        assert!(cmd.contains("docker compose -p 'web' -f '/srv/web/compose.yaml' -f '/srv/web/dev.yaml' 'up' '-d'"), "{cmd}");
        assert!(cmd.contains("elif command -v podman"), "{cmd}");
    }

    #[test]
    fn runs_on_the_host_shell() {
        // The generated script is valid sh, whatever is installed.
        let p = ComposeProject::from_file(std::path::Path::new("/nonexistent/compose.yaml"));
        let out = std::process::Command::new("sh")
            .args(["-n", "-c", &command(&p, &["ps"], true)])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
