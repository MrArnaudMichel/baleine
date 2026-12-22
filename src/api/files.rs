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

/// Upload a local file into a directory of the container.
pub async fn upload_file(id: String, dir: String, name: String, data: Vec<u8>) -> Result<()> {
    let mut builder = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_size(data.len() as u64);
    header.set_mode(0o644);
    header.set_mtime(crate::format::now().max(0) as u64);
    header.set_cksum();
    builder.append_data(&mut header, &name, data.as_slice())?;
    let tar = builder.into_inner()?;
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
