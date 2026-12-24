//! Engine operations used by the UI. Every function here is meant to run on the
//! Tokio runtime (see `runtime::run`), and returns plain data the UI can show.

use crate::engine::docker;
use anyhow::{Result, anyhow};
use bollard::models::*;
use bollard::query_parameters as qp;
use futures_util::StreamExt;
use std::collections::HashMap;

mod build;
pub mod compose;
mod pods;
pub use pods::*;
mod containers;
mod exec;
mod files;
mod images;
mod networks;
pub mod registry;
mod run;
mod scan;
mod secrets;
mod stats;
mod system;
mod volumes;

pub use build::*;
pub use containers::*;
pub use exec::*;
pub use files::*;
pub use images::*;
pub use networks::*;
pub use run::*;
pub use scan::*;
pub use secrets::*;
pub use stats::*;
pub use system::*;
pub use volumes::*;

fn enum_str<T: std::fmt::Display>(v: &Option<T>) -> String {
    v.as_ref()
        .map(|s| s.to_string().to_lowercase())
        .unwrap_or_default()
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

/// An HTTP request to the engine socket for the endpoints bollard has no
/// wrapper for (Podman's libpod API, /auth). HTTP/1.0 keeps the response
/// unchunked. Returns the status code and the body; Unix sockets only.
pub(crate) async fn raw_request(
    method: &str,
    path: &str,
    body: Option<String>,
) -> Result<(u16, String)> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let socket = crate::engine::current_socket()
        .ok_or_else(|| anyhow!("this needs an engine reached through a Unix socket"))?;
    let body = body.unwrap_or_default();
    let request = format!(
        "{method} {path} HTTP/1.0\r\nHost: d\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let mut stream = tokio::net::UnixStream::connect(&socket).await?;
    stream.write_all(request.as_bytes()).await?;
    let mut response = Vec::new();
    tokio::time::timeout(
        std::time::Duration::from_secs(120),
        stream.read_to_end(&mut response),
    )
    .await
    .map_err(|_| anyhow!("the engine did not answer"))??;
    let response = String::from_utf8_lossy(&response);
    let (head, body) = response.split_once("\r\n\r\n").unwrap_or((&response, ""));
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    Ok((status, body.to_string()))
}

/// The "message" of an engine error body, or the HTTP status.
pub(crate) fn error_message(status: u16, body: &str) -> String {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v["message"].as_str().map(String::from))
        .unwrap_or_else(|| format!("HTTP {status}"))
}

/// Whether the engines accept `name` for a container or a volume: Docker
/// and Podman require `[a-zA-Z0-9][a-zA-Z0-9_.-]*`, so no spaces.
pub fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(valid_name("web-1"));
        assert!(valid_name("a.b_c"));
        assert!(!valid_name("Website demo"));
        assert!(!valid_name("-web"));
        assert!(!valid_name("café"));
        assert!(!valid_name(""));
    }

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
            // Upload files and a folder, edit a file keeping its mode,
            // download a folder.
            let local = std::env::temp_dir().join("baleine-files-it");
            let _ = std::fs::remove_dir_all(&local);
            std::fs::create_dir_all(local.join("dir/sub")).unwrap();
            std::fs::write(local.join("x.txt"), "hi there").unwrap();
            std::fs::write(local.join("dir/sub/y.txt"), "deep").unwrap();
            let n = upload_paths(
                id.clone(),
                "/tmp".into(),
                vec![local.join("x.txt"), local.join("dir")],
            )
            .await
            .unwrap();
            assert_eq!(n, 2);
            let tar = download_path(id.clone(), "/tmp/x.txt".into())
                .await
                .unwrap();
            assert_eq!(first_file_from_tar(&tar).unwrap(), b"hi there");
            exec_capture(
                id.clone(),
                vec!["chmod".into(), "750".into(), "/tmp/x.txt".into()],
            )
            .await
            .unwrap();
            let (data, meta) = read_file(id.clone(), "/tmp/x.txt".into()).await.unwrap();
            assert_eq!(data, b"hi there");
            write_file(id.clone(), "/tmp/x.txt".into(), b"edited".to_vec(), meta)
                .await
                .unwrap();
            let (data, meta2) = read_file(id.clone(), "/tmp/x.txt".into()).await.unwrap();
            assert_eq!(data, b"edited");
            assert_eq!(meta2.mode & 0o777, 0o750);
            let out = local.join("out");
            std::fs::create_dir_all(&out).unwrap();
            download_to(id.clone(), "/tmp/dir".into(), out.clone())
                .await
                .unwrap();
            assert_eq!(
                std::fs::read_to_string(out.join("dir/sub/y.txt")).unwrap(),
                "deep"
            );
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
            // Left over by an interrupted run.
            let _ = container_action("baleine-sleeper".into(), ContainerAction::Remove).await;
            let _ = remove_network("baleine-net".into()).await;
            run_container(RunOptions {
                image: "docker.io/library/alpine:latest".into(),
                name: "baleine-sleeper".into(),
                command: "sleep 600".into(),
                ..Default::default()
            })
            .await
            .unwrap();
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
            connect_network("baleine-net".into(), "baleine-sleeper".into())
                .await
                .unwrap();
            let nets = list_networks().await.unwrap();
            assert!(
                nets.iter()
                    .find(|n| n.name == "baleine-net")
                    .unwrap()
                    .containers
                    .contains(&"baleine-sleeper".to_string())
            );
            disconnect_network("baleine-net".into(), "baleine-sleeper".into())
                .await
                .unwrap();
            remove_network(n.id.clone()).await.unwrap();
            container_action("baleine-sleeper".into(), ContainerAction::Remove)
                .await
                .unwrap();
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

    #[test]
    #[ignore]
    fn login_rejects_wrong_credentials() {
        rt().block_on(async {
            connect().await;
            let r = registry::login(
                "docker.io".into(),
                "baleine-no-such-user-0".into(),
                "wrong".into(),
            )
            .await;
            let e = r.expect_err("wrong credentials must fail");
            assert!(format!("{e:#}").contains("login failed"), "{e:#}");
        });
    }

    #[test]
    #[ignore]
    fn compose_up_and_down() {
        rt().block_on(async {
            connect().await;
            let dir = std::env::temp_dir().join("baleine-compose-it");
            std::fs::create_dir_all(&dir).unwrap();
            let file = dir.join("compose.yaml");
            std::fs::write(
                &file,
                "services:\n  sleeper:\n    image: docker.io/library/alpine:latest\n    command: sleep 600\n",
            )
            .unwrap();
            let project = compose::ComposeProject::from_file(&file);
            let podman = std::env::var("DOCKER_HOST").unwrap_or_default().contains("podman");
            for args in [&["up", "-d"][..], &["down"][..]] {
                let rx = compose::run(&project, args, podman);
                let mut log = String::new();
                let mut result = None;
                while let Ok(o) = rx.recv().await {
                    match o {
                        crate::engine::HostOutput::Line(l) => log.push_str(&format!("{l}\n")),
                        crate::engine::HostOutput::Exit(r) => result = Some(r),
                    }
                }
                assert_eq!(result, Some(Ok(())), "compose {args:?}:\n{log}");
                if args[0] == "up" {
                    let running = list_containers().await.unwrap();
                    assert!(
                        running.iter().any(|c| c.project.as_deref() == Some("baleine-compose-it")
                            && c.is_running()),
                        "{log}"
                    );
                }
            }
        });
    }

    #[test]
    #[ignore]
    fn podman_pods() {
        rt().block_on(async {
            connect().await;
            let Ok(pods) = list_pods().await else {
                eprintln!("not a Podman engine: skipped");
                return;
            };
            let _ = pods;
            let _ = std::process::Command::new("podman")
                .args(["pod", "rm", "-f", "baleine-it-pod"])
                .output();
            let ok = std::process::Command::new("podman")
                .args(["pod", "create", "--name", "baleine-it-pod"])
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if !ok {
                eprintln!("no podman command: skipped");
                return;
            }
            let find = || async {
                list_pods()
                    .await
                    .unwrap()
                    .into_iter()
                    .find(|p| p.name == "baleine-it-pod")
            };
            let pod = find().await.expect("pod listed");
            pod_action(pod.id.clone(), PodAction::Start).await.unwrap();
            assert!(find().await.unwrap().is_running());
            pod_action(pod.id.clone(), PodAction::Stop).await.unwrap();
            assert!(!find().await.unwrap().is_running());
            pod_action(pod.id.clone(), PodAction::Remove).await.unwrap();
            assert!(find().await.is_none());
        });
    }

    #[test]
    #[ignore]
    fn edit_and_recreate() {
        rt().block_on(async {
            connect().await;
            let _ = container_action("baleine-edit".into(), ContainerAction::Remove).await;
            let opts = RunOptions {
                image: "docker.io/library/alpine:latest".into(),
                name: "baleine-edit".into(),
                env: vec![("A".into(), "1".into())],
                ports: vec![("18082".into(), "80".into(), "tcp".into())],
                command: "sleep 600".into(),
                labels: vec![("baleine.test".into(), "yes".into())],
                hostname: "edited".into(),
                cap_drop: vec!["CHOWN".into()],
                restart: "unless-stopped".into(),
                ..Default::default()
            };
            let id = run_container(opts).await.unwrap();
            let read = options_from_container(id.clone()).await.unwrap();
            assert_eq!(read.name, "baleine-edit");
            assert_eq!(read.env, vec![("A".to_string(), "1".to_string())]);
            assert_eq!(
                read.ports,
                vec![("18082".into(), "80".into(), "tcp".into())]
            );
            assert_eq!(read.command, "sleep 600");
            assert_eq!(read.labels, vec![("baleine.test".into(), "yes".into())]);
            assert_eq!(read.hostname, "edited");
            assert_eq!(read.restart, "unless-stopped");
            assert!(
                read.cap_drop.iter().any(|c| c.contains("CHOWN")),
                "{:?}",
                read.cap_drop
            );
            let mut changed = read.clone();
            changed.env.push(("B".into(), "2".into()));
            let new_id = recreate_container(id.clone(), changed).await.unwrap();
            assert_ne!(new_id, id);
            let containers = list_containers().await.unwrap();
            assert!(
                !containers.iter().any(|c| c.id == id),
                "old container removed"
            );
            let again = options_from_container(new_id.clone()).await.unwrap();
            assert_eq!(again.name, "baleine-edit");
            assert!(again.env.contains(&("B".to_string(), "2".to_string())));
            // A failing recreation restores the old container.
            let mut broken = again.clone();
            broken.image = "docker.io/library/baleine-no-such-image:0".into();
            assert!(recreate_container(new_id.clone(), broken).await.is_err());
            let c = list_containers()
                .await
                .unwrap()
                .into_iter()
                .find(|c| c.id == new_id)
                .unwrap();
            assert_eq!(c.name, "baleine-edit");
            assert!(c.is_running());
            container_action(new_id, ContainerAction::Remove)
                .await
                .unwrap();
        });
    }

    #[test]
    #[ignore]
    fn volume_backup_restore_and_clone() {
        rt().block_on(async {
            connect().await;
            for v in ["baleine-vol-a", "baleine-vol-b", "baleine-vol-c"] {
                let _ = remove_volume(v.into()).await;
            }
            create_volume("baleine-vol-a".into(), String::new(), Default::default())
                .await
                .unwrap();
            // Write a file through a helper, as the browser does.
            let helper = volume_helper("baleine-vol-a".into()).await.unwrap();
            assert!(
                !list_containers()
                    .await
                    .unwrap()
                    .iter()
                    .any(|c| c.id == helper),
                "helpers are hidden"
            );
            let local = std::env::temp_dir().join("baleine-vol-it");
            let _ = std::fs::remove_dir_all(&local);
            std::fs::create_dir_all(local.join("data")).unwrap();
            std::fs::write(local.join("data/hello.txt"), "volume data").unwrap();
            upload_paths(
                helper.clone(),
                HELPER_MOUNT.into(),
                vec![local.join("data")],
            )
            .await
            .unwrap();
            remove_helper(helper).await.unwrap();

            let backup = local.join("a.tar");
            let size = backup_volume("baleine-vol-a".into(), backup.clone())
                .await
                .unwrap();
            assert!(size > 0);
            let names: Vec<String> = tar::Archive::new(std::fs::File::open(&backup).unwrap())
                .entries()
                .unwrap()
                .map(|e| e.unwrap().path().unwrap().display().to_string())
                .collect();
            assert!(
                names.iter().any(|n| n.ends_with("data/hello.txt")),
                "{names:?}"
            );

            create_volume("baleine-vol-b".into(), String::new(), Default::default())
                .await
                .unwrap();
            restore_volume("baleine-vol-b".into(), backup)
                .await
                .unwrap();
            clone_volume("baleine-vol-b".into(), "baleine-vol-c".into())
                .await
                .unwrap();
            let helper = volume_helper("baleine-vol-c".into()).await.unwrap();
            let (data, _) = read_file(helper.clone(), format!("{HELPER_MOUNT}/data/hello.txt"))
                .await
                .unwrap();
            assert_eq!(data, b"volume data");
            // A helper left behind is removed at the next connection.
            remove_stale_helpers().await.unwrap();
            assert!(inspect_container_json(helper).await.is_err());
            for v in ["baleine-vol-a", "baleine-vol-b", "baleine-vol-c"] {
                remove_volume(v.into()).await.unwrap();
            }
        });
    }

    #[test]
    #[ignore]
    fn scan_and_sbom() {
        rt().block_on(async {
            connect().await;
            let r = scan_image("docker.io/library/alpine:latest".into())
                .await
                .unwrap();
            assert!(r.os.starts_with("alpine"), "{r:?}");
            let dest = std::env::temp_dir().join("baleine-sbom.json");
            export_sbom(
                "docker.io/library/alpine:latest".into(),
                "cyclonedx".into(),
                dest.clone(),
            )
            .await
            .unwrap();
            let sbom: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&dest).unwrap()).unwrap();
            assert_eq!(sbom["bomFormat"], "CycloneDX");
            assert!(sbom["components"].as_array().is_some_and(|c| !c.is_empty()));
            let helpers = docker()
                .unwrap()
                .list_containers(Some(qp::ListContainersOptions {
                    all: true,
                    filters: Some(HashMap::from([("label".into(), vec![HELPER_LABEL.into()])])),
                    ..Default::default()
                }))
                .await
                .unwrap();
            assert!(helpers.is_empty(), "scan containers are removed");
        });
    }

    #[test]
    #[ignore]
    fn secrets() {
        rt().block_on(async {
            connect().await;
            let podman = crate::engine::podman_available().await;
            let (secrets, _) = secrets_support(podman).await.unwrap();
            if !secrets {
                eprintln!("secrets need Podman or Docker Swarm: skipped");
                return;
            }
            for s in list_secrets(SecretKind::Secret).await.unwrap() {
                if s.name == "baleine-test-secret" {
                    remove_secret(SecretKind::Secret, s.id).await.unwrap();
                }
            }
            let id = create_secret(
                SecretKind::Secret,
                "baleine-test-secret".into(),
                b"s3cr3t".to_vec(),
            )
            .await
            .unwrap();
            let list = list_secrets(SecretKind::Secret).await.unwrap();
            assert!(
                list.iter()
                    .any(|s| s.id == id && s.name == "baleine-test-secret" && s.created > 0)
            );
            remove_secret(SecretKind::Secret, id.clone()).await.unwrap();
            assert!(
                !list_secrets(SecretKind::Secret)
                    .await
                    .unwrap()
                    .iter()
                    .any(|s| s.id == id)
            );
        });
    }
}
