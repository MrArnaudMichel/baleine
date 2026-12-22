//! Images: list, pull, push, tag, save, load, Docker Hub search.

use super::*;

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
    /// "repo@sha256:…" digests of the registries the image came from.
    pub digests: Vec<String>,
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
                digests: img.repo_digests.clone(),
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
                    digests: img.repo_digests.clone(),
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

pub(super) fn split_reference(reference: &str) -> (String, String) {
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
        let creds = registry::credentials_for(&image).await;
        let mut s = d.create_image(
            Some(qp::CreateImageOptions {
                from_image: Some(image),
                tag: Some(tag),
                ..Default::default()
            }),
            None,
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
        let creds = registry::credentials_for(&image).await;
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
    let s = docker()?.export_image(&reference, None::<qp::ExportImageOptions>);
    write_stream(s, &dest).await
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

/// Deletes a partly written file unless [`PartialFile::keep`] was called,
/// so a failed or cancelled download leaves nothing behind.
pub(crate) struct PartialFile {
    path: std::path::PathBuf,
    keep: bool,
}

impl PartialFile {
    pub(crate) fn new(dest: &std::path::Path) -> Self {
        let mut name = dest.file_name().unwrap_or_default().to_os_string();
        name.push(".part");
        Self {
            path: dest.with_file_name(name),
            keep: false,
        }
    }

    pub(crate) fn path(&self) -> &std::path::Path {
        &self.path
    }

    /// Move the finished file to `dest`.
    pub(crate) fn keep(mut self, dest: &std::path::Path) -> Result<()> {
        std::fs::rename(&self.path, dest)?;
        self.keep = true;
        Ok(())
    }
}

impl Drop for PartialFile {
    fn drop(&mut self) {
        if !self.keep {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Write a byte stream from the engine to `dest`, atomically.
pub(crate) async fn write_stream<S, E>(mut s: S, dest: &std::path::Path) -> Result<u64>
where
    S: futures_util::Stream<Item = std::result::Result<bytes::Bytes, E>> + Unpin,
    E: std::error::Error + Send + Sync + 'static,
{
    use tokio::io::AsyncWriteExt;
    let part = PartialFile::new(dest);
    let mut f = tokio::fs::File::create(part.path()).await?;
    let mut total = 0u64;
    while let Some(chunk) = s.next().await {
        let chunk = chunk?;
        total += chunk.len() as u64;
        f.write_all(&chunk).await?;
    }
    f.flush().await?;
    drop(f);
    part.keep(dest)?;
    Ok(total)
}

/// Whether the registry has a newer version of a local image: compares the
/// digest of `reference` in the registry with the digests the image was
/// pulled with. Ok(None) for images that do not come from a registry.
pub async fn update_available(reference: String, digests: Vec<String>) -> Result<Option<bool>> {
    if digests.is_empty() {
        return Ok(None);
    }
    let (repo, _) = split_reference(&reference);
    let creds = registry::credentials_for(&repo).await;
    let remote = docker()?
        .inspect_registry_image(&reference, creds)
        .await?
        .descriptor
        .digest
        .unwrap_or_default();
    if remote.is_empty() {
        return Ok(None);
    }
    // Docker and Podman write the repository in different forms
    // ("nginx", "docker.io/library/nginx"): compare the digests only.
    Ok(Some(
        !digests.iter().any(|d| d.ends_with(&format!("@{remote}"))),
    ))
}

/// [`update_available`] for many images, a few at a time. Images whose
/// check fails (offline, private registry…) are left out.
pub async fn updates_available(
    images: Vec<(String, Vec<String>)>,
) -> Result<HashMap<String, bool>> {
    use futures_util::stream::{self, StreamExt};
    let results: Vec<(String, Option<bool>)> = stream::iter(images)
        .map(|(reference, digests)| async move {
            let r = tokio::time::timeout(
                std::time::Duration::from_secs(20),
                update_available(reference.clone(), digests),
            )
            .await;
            (reference, r.ok().and_then(|r| r.ok()).flatten())
        })
        .buffer_unordered(4)
        .collect()
        .await;
    Ok(results
        .into_iter()
        .filter_map(|(r, u)| u.map(|u| (r, u)))
        .collect())
}
