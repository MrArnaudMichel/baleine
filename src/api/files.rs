//! File browser: list, download and upload files in containers.

use super::*;

#[derive(Debug, Clone)]
pub struct FileEntry {
    pub name: String,
    pub is_dir: bool,
    pub is_link: bool,
    pub size: i64,
    pub mode: String,
    pub modified: String,
}

/// List a directory inside a container using `ls`, which works with both
/// GNU coreutils and busybox.
pub async fn list_dir(id: String, path: String) -> Result<Vec<FileEntry>> {
    let (out, err) = exec_capture(
        id,
        vec!["ls".into(), "-lA".into(), "--".into(), path.clone()],
    )
    .await?;
    if out.trim().is_empty() && !err.trim().is_empty() {
        return Err(anyhow!(err.trim().to_string()));
    }
    let mut entries = Vec::new();
    for line in out.lines() {
        if line.starts_with("total ") || line.trim().is_empty() {
            continue;
        }
        // perms links owner group size month day time/year name...
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 9 {
            continue;
        }
        let mode = parts[0].to_string();
        // Device files have "maj, min" instead of a size.
        let (size, date_start) = if parts[4].ends_with(',') {
            (0, 6)
        } else {
            (parts[4].parse().unwrap_or(0), 5)
        };
        if parts.len() < date_start + 4 {
            continue;
        }
        let modified = parts[date_start..date_start + 3].join(" ");
        let mut name = parts[date_start + 3..].join(" ");
        let is_link = mode.starts_with('l');
        if is_link && let Some(i) = name.find(" -> ") {
            name.truncate(i);
        }
        entries.push(FileEntry {
            is_dir: mode.starts_with('d'),
            is_link,
            name,
            size,
            mode,
            modified,
        });
    }
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(entries)
}

/// Download a file or folder from a container as a tar archive.
pub async fn download_path(id: String, path: String) -> Result<Vec<u8>> {
    let mut s =
        docker()?.download_from_container(&id, Some(qp::DownloadFromContainerOptions { path }));
    let mut buf = Vec::new();
    while let Some(chunk) = s.next().await {
        buf.extend_from_slice(&chunk?);
    }
    Ok(buf)
}

/// Extract the first regular file of a tar archive.
pub fn first_file_from_tar(data: &[u8]) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut ar = tar::Archive::new(data);
    for entry in ar.entries()? {
        let mut entry = entry?;
        if entry.header().entry_type().is_file() {
            let mut out = Vec::new();
            entry.read_to_end(&mut out)?;
            return Ok(out);
        }
    }
    Err(anyhow!("the archive contains no regular file"))
}

/// Owner and permissions of a file, kept when it is written back.
#[derive(Debug, Clone, Copy)]
pub struct FileMeta {
    pub mode: u32,
    pub uid: u64,
    pub gid: u64,
}

/// The content and metadata of a regular file of a container.
pub async fn read_file(id: String, path: String) -> Result<(Vec<u8>, FileMeta)> {
    use std::io::Read;
    let tar = download_path(id, path).await?;
    let mut ar = tar::Archive::new(tar.as_slice());
    for entry in ar.entries()? {
        let mut entry = entry?;
        let h = entry.header();
        if h.entry_type().is_file() {
            let meta = FileMeta {
                mode: h.mode().unwrap_or(0o644),
                uid: h.uid().unwrap_or(0),
                gid: h.gid().unwrap_or(0),
            };
            let mut out = Vec::new();
            entry.read_to_end(&mut out)?;
            return Ok((out, meta));
        }
    }
    Err(anyhow!("not a regular file"))
}

/// Replace a file of a container, keeping its owner and permissions.
pub async fn write_file(id: String, path: String, data: Vec<u8>, meta: FileMeta) -> Result<()> {
    let (dir, name) = match path.rsplit_once('/') {
        Some(("", n)) => ("/".to_string(), n.to_string()),
        Some((d, n)) => (d.to_string(), n.to_string()),
        None => return Err(anyhow!("not an absolute path: {path}")),
    };
    let mut builder = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_size(data.len() as u64);
    header.set_mode(meta.mode);
    header.set_uid(meta.uid);
    header.set_gid(meta.gid);
    header.set_mtime(crate::format::now().max(0) as u64);
    header.set_cksum();
    builder.append_data(&mut header, &name, data.as_slice())?;
    upload_tar(id, dir, builder.into_inner()?).await
}

async fn upload_tar(id: String, dir: String, tar: Vec<u8>) -> Result<()> {
    docker()?
        .upload_to_container(
            &id,
            Some(qp::UploadToContainerOptions {
                path: dir,
                ..Default::default()
            }),
            bollard::body_full(tar.into()),
        )
        .await?;
    Ok(())
}

/// Copy local files and folders (recursively) into the folder `dir` of a
/// container. Returns how many top-level items were copied.
pub async fn upload_paths(
    id: String,
    dir: String,
    paths: Vec<std::path::PathBuf>,
) -> Result<usize> {
    let n = paths.len();
    let tar = tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
        let mut builder = tar::Builder::new(Vec::new());
        builder.follow_symlinks(false);
        for p in &paths {
            let name = p
                .file_name()
                .ok_or_else(|| anyhow!("cannot copy {}", p.display()))?;
            if p.is_dir() {
                builder.append_dir_all(name, p)?;
            } else {
                builder.append_path_with_name(p, name)?;
            }
        }
        Ok(builder.into_inner()?)
    })
    .await??;
    upload_tar(id, dir, tar).await?;
    Ok(n)
}

/// Copy a file or folder of a container into the local folder `dest`.
pub async fn download_to(id: String, path: String, dest: std::path::PathBuf) -> Result<()> {
    let tar = download_path(id, path).await?;
    tokio::task::spawn_blocking(move || -> Result<()> {
        let mut ar = tar::Archive::new(tar.as_slice());
        // Keep the user's ownership; unpack() refuses paths outside `dest`.
        ar.set_preserve_permissions(false);
        ar.set_overwrite(true);
        ar.unpack(&dest)?;
        Ok(())
    })
    .await??;
    Ok(())
}
