//! Disk usage, clean-up and the engine event stream.

use super::*;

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
