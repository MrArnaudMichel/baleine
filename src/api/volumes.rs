//! Volumes.

use super::*;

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

// Volumes are only reachable through containers: browsing, backing up,
// restoring and cloning use short-lived helper containers, hidden from the
// lists and removed afterwards (or at the next connection).

/// Label of helper containers.
pub const HELPER_LABEL: &str = "fr.arnaudmichel.baleine.helper";
/// Small image with a shell, `ls` and `cp`, for helper containers.
const HELPER_IMAGE: &str = "docker.io/library/busybox:stable";
/// Where helpers mount the volume.
pub const HELPER_MOUNT: &str = "/volume";

/// Create and start a helper container with the volumes `mounts`
/// ((volume, path in the container, read only)). Returns its id.
async fn start_helper(mounts: Vec<(String, String, bool)>) -> Result<String> {
    let d = docker()?;
    if !image_exists(&d, HELPER_IMAGE).await {
        let rx = pull_image(HELPER_IMAGE.to_string());
        while let Ok(p) = rx.recv().await {
            if let Progress::Error(e) = p {
                return Err(anyhow!("cannot pull {HELPER_IMAGE}: {e}"));
            }
        }
    }
    let binds = mounts
        .iter()
        .map(|(v, p, ro)| format!("{v}:{p}{}", if *ro { ":ro" } else { "" }))
        .collect();
    let config = ContainerCreateBody {
        image: Some(HELPER_IMAGE.into()),
        // Exits at once on SIGTERM (a plain `sleep` as PID 1 ignores it).
        cmd: Some(vec![
            "sh".into(),
            "-c".into(),
            "trap 'exit 0' TERM; while :; do sleep 3600 & wait; done".into(),
        ]),
        labels: Some(HashMap::from([(
            HELPER_LABEL.to_string(),
            "volume".to_string(),
        )])),
        network_disabled: Some(true),
        host_config: Some(HostConfig {
            binds: Some(binds),
            network_mode: Some("none".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let name = format!("baleine-helper-{}", crate::format::now());
    let id = d
        .create_container(
            Some(qp::CreateContainerOptions {
                name: Some(name),
                ..Default::default()
            }),
            config,
        )
        .await?
        .id;
    if let Err(e) = d
        .start_container(&id, None::<qp::StartContainerOptions>)
        .await
    {
        let _ = remove_helper(id).await;
        return Err(e.into());
    }
    Ok(id)
}

/// A helper container to browse `volume` (mounted on [`HELPER_MOUNT`]).
pub async fn volume_helper(volume: String) -> Result<String> {
    start_helper(vec![(volume, HELPER_MOUNT.into(), false)]).await
}

pub async fn remove_helper(id: String) -> Result<()> {
    docker()?
        .remove_container(
            &id,
            Some(qp::RemoveContainerOptions {
                force: true,
                ..Default::default()
            }),
        )
        .await?;
    Ok(())
}

/// Remove the helpers left by a crash. Only one Baleine runs at a time
/// (GApplication), so any helper left is unused.
pub async fn remove_stale_helpers() -> Result<()> {
    let d = docker()?;
    let list = d
        .list_containers(Some(qp::ListContainersOptions {
            all: true,
            filters: Some(HashMap::from([(
                "label".to_string(),
                vec![HELPER_LABEL.to_string()],
            )])),
            ..Default::default()
        }))
        .await?;
    for c in list {
        if let Some(id) = c.id {
            let _ = remove_helper(id).await;
        }
    }
    Ok(())
}

/// Run `f` with a helper container, removed afterwards whatever happens.
async fn with_helper<T, F, Fut>(mounts: Vec<(String, String, bool)>, f: F) -> Result<T>
where
    F: FnOnce(String) -> Fut,
    Fut: std::future::Future<Output = Result<T>>,
{
    let id = start_helper(mounts).await?;
    let r = f(id.clone()).await;
    let _ = remove_helper(id).await;
    r
}

/// Write the content of `volume` to a tar archive. Returns its size.
pub async fn backup_volume(volume: String, dest: std::path::PathBuf) -> Result<u64> {
    with_helper(vec![(volume, HELPER_MOUNT.into(), true)], |id| async move {
        let s = docker()?.download_from_container(
            &id,
            Some(qp::DownloadFromContainerOptions {
                // "/." puts the content at the root of the archive.
                path: format!("{HELPER_MOUNT}/."),
            }),
        );
        write_stream(s, &dest).await
    })
    .await
}

/// Extract a tar archive into `volume` (files already there are kept
/// unless the archive replaces them).
pub async fn restore_volume(volume: String, src: std::path::PathBuf) -> Result<()> {
    let file = tokio::fs::File::open(&src).await?;
    with_helper(
        vec![(volume, HELPER_MOUNT.into(), false)],
        |id| async move {
            // Stream the file: archives can be larger than memory.
            let chunks = futures_util::stream::unfold(file, |mut f| async move {
                use tokio::io::AsyncReadExt;
                let mut buf = vec![0u8; 256 * 1024];
                match f.read(&mut buf).await {
                    Ok(0) => None,
                    Ok(n) => {
                        buf.truncate(n);
                        Some((Ok(bytes::Bytes::from(buf)), f))
                    }
                    Err(e) => Some((Err(e), f)),
                }
            });
            docker()?
                .upload_to_container(
                    &id,
                    Some(qp::UploadToContainerOptions {
                        path: HELPER_MOUNT.into(),
                        ..Default::default()
                    }),
                    bollard::body_try_stream(chunks),
                )
                .await?;
            Ok(())
        },
    )
    .await
}

/// Create the volume `target` with a copy of the content of `source`.
pub async fn clone_volume(source: String, target: String) -> Result<()> {
    let driver = docker()?.inspect_volume(&source).await?.driver;
    create_volume(target.clone(), driver, HashMap::new()).await?;
    with_helper(
        vec![
            (source, "/from".into(), true),
            (target, "/to".into(), false),
        ],
        |id| async move {
            let (out, err) = exec_capture(
                id,
                vec![
                    "sh".into(),
                    "-c".into(),
                    "cp -a /from/. /to/ && echo baleine-done".into(),
                ],
            )
            .await?;
            if out.contains("baleine-done") {
                Ok(())
            } else {
                Err(anyhow!("copy failed: {}", err.trim()))
            }
        },
    )
    .await
}
