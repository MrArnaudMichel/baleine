//! Image builds from a local context directory.

use super::*;

#[derive(Debug, Clone)]
pub enum BuildEvent {
    Line(String),
    Error(String),
    Done(Option<String>),
}

pub(super) fn tar_directory(dir: &std::path::Path) -> Result<Vec<u8>> {
    let mut builder = tar::Builder::new(Vec::new());
    builder.follow_symlinks(false);
    let ignore = read_dockerignore(dir);
    add_dir(&mut builder, dir, dir, &ignore)?;
    Ok(builder.into_inner()?)
}

pub(super) fn read_dockerignore(dir: &std::path::Path) -> Vec<String> {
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

pub(super) fn ignored(rel: &str, patterns: &[String]) -> bool {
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

pub(super) fn add_dir(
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
