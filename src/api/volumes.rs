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
