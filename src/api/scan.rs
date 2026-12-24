//! Vulnerability scans and software bills of materials (SBOM) of images,
//! made by Trivy run in a helper container: nothing to install on the host.
//! Trivy reads the image through the engine socket, mounted into it.

use super::*;
use serde::Deserialize;

const TRIVY_IMAGE: &str = "docker.io/aquasec/trivy:latest";
/// Named volume keeping Trivy's vulnerability database between scans.
const CACHE_VOLUME: &str = "baleine-trivy-cache";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Critical,
    High,
    Medium,
    Low,
    Unknown,
}

impl Severity {
    fn parse(s: &str) -> Self {
        match s {
            "CRITICAL" => Self::Critical,
            "HIGH" => Self::High,
            "MEDIUM" => Self::Medium,
            "LOW" => Self::Low,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Vulnerability {
    pub id: String,
    pub package: String,
    pub installed: String,
    /// Empty when no fixed version exists yet.
    pub fixed: String,
    pub severity: Severity,
    pub title: String,
    pub url: String,
    /// Where the package was found ("alpine 3.20", "app/package-lock.json").
    pub target: String,
}

#[derive(Debug, Clone, Default)]
pub struct ScanReport {
    pub os: String,
    pub vulnerabilities: Vec<Vulnerability>,
}

impl ScanReport {
    pub fn count(&self, s: Severity) -> usize {
        self.vulnerabilities
            .iter()
            .filter(|v| v.severity == s)
            .count()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct TrivyReport {
    #[serde(default)]
    metadata: TrivyMetadata,
    #[serde(default)]
    results: Vec<TrivyResult>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase")]
struct TrivyMetadata {
    #[serde(rename = "OS")]
    os: Option<TrivyOs>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct TrivyOs {
    family: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct TrivyResult {
    target: String,
    #[serde(default)]
    vulnerabilities: Vec<TrivyVuln>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct TrivyVuln {
    #[serde(rename = "VulnerabilityID")]
    id: String,
    pkg_name: String,
    #[serde(default)]
    installed_version: String,
    #[serde(default)]
    fixed_version: String,
    #[serde(default)]
    severity: String,
    #[serde(default)]
    title: String,
    #[serde(rename = "PrimaryURL", default)]
    url: String,
}

/// Parse `trivy image --format json` output, most severe first.
pub fn parse_report(json: &str) -> Result<ScanReport> {
    let r: TrivyReport = serde_json::from_str(json)?;
    let mut vulnerabilities: Vec<Vulnerability> = r
        .results
        .into_iter()
        .flat_map(|res| {
            let target = res.target;
            res.vulnerabilities.into_iter().map(move |v| Vulnerability {
                id: v.id,
                package: v.pkg_name,
                installed: v.installed_version,
                fixed: v.fixed_version,
                severity: Severity::parse(&v.severity),
                title: v.title,
                url: v.url,
                target: target.clone(),
            })
        })
        .collect();
    vulnerabilities.sort_by(|a, b| a.severity.cmp(&b.severity).then(a.id.cmp(&b.id)));
    Ok(ScanReport {
        os: r
            .metadata
            .os
            .map(|o| format!("{} {}", o.family, o.name))
            .unwrap_or_default(),
        vulnerabilities,
    })
}

/// Where Trivy writes its report in its container.
const REPORT: &str = "/tmp/baleine-report";

/// Run Trivy with `args` and return its report.
async fn trivy(mut args: Vec<String>) -> Result<String> {
    // Options go after the subcommand ("image").
    args.splice(1..1, ["--output".to_string(), REPORT.to_string()]);
    let d = docker()?;
    if !image_exists(&d, TRIVY_IMAGE).await {
        let rx = pull_image(TRIVY_IMAGE.to_string());
        while let Ok(p) = rx.recv().await {
            if let Progress::Error(e) = p {
                return Err(anyhow!("cannot pull {TRIVY_IMAGE}: {e}"));
            }
        }
    }
    // The socket as the engine's host sees it: the local one, or the usual
    // path on a remote engine.
    let socket = crate::engine::current_socket()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "/var/run/docker.sock".into());
    let config = ContainerCreateBody {
        image: Some(TRIVY_IMAGE.into()),
        cmd: Some(args),
        env: Some(vec!["DOCKER_HOST=unix:///var/run/docker.sock".into()]),
        labels: Some(HashMap::from([(
            HELPER_LABEL.to_string(),
            "scan".to_string(),
        )])),
        host_config: Some(HostConfig {
            binds: Some(vec![
                format!("{socket}:/var/run/docker.sock"),
                format!("{CACHE_VOLUME}:/root/.cache"),
            ]),
            // SELinux would forbid the container to use the socket.
            security_opt: Some(vec!["label=disable".into()]),
            ..Default::default()
        }),
        ..Default::default()
    };
    let id = d
        .create_container(
            Some(qp::CreateContainerOptions {
                name: Some(format!("baleine-scan-{}", crate::format::now())),
                ..Default::default()
            }),
            config,
        )
        .await?
        .id;
    let result = async {
        d.start_container(&id, None::<qp::StartContainerOptions>)
            .await?;
        let mut wait = d.wait_container(&id, None::<qp::WaitContainerOptions>);
        let mut code = 0;
        while let Some(r) = wait.next().await {
            match r {
                Ok(w) => code = w.status_code,
                // bollard reports a non-zero exit as an error.
                Err(bollard::errors::Error::DockerContainerWaitError { code: c, .. }) => code = c,
                Err(e) => return Err(e.into()),
            }
        }
        // Large reports get cut when read from the logs: Trivy writes them
        // to a file, read back through the archive API.
        if code != 0 {
            let mut logs = d.logs(
                &id,
                Some(qp::LogsOptions {
                    stdout: true,
                    stderr: true,
                    tail: "20".into(),
                    ..Default::default()
                }),
            );
            let mut err = Vec::new();
            while let Some(Ok(chunk)) = logs.next().await {
                err.extend_from_slice(&chunk.into_bytes());
            }
            let err = String::from_utf8_lossy(&err);
            let last = err
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("")
                .trim();
            return Err(anyhow!("Trivy failed ({code}): {last}"));
        }
        let tar = download_path(id.clone(), REPORT.into()).await?;
        let out = first_file_from_tar(&tar)?;
        Ok(String::from_utf8_lossy(&out).into_owned())
    }
    .await;
    let _ = remove_helper(id).await;
    result
}

/// Look for known vulnerabilities in the packages of an image.
pub async fn scan_image(reference: String) -> Result<ScanReport> {
    let out = trivy(vec![
        "image".into(),
        "--quiet".into(),
        "--format".into(),
        "json".into(),
        "--scanners".into(),
        "vuln".into(),
        "--image-src".into(),
        "docker".into(),
        reference,
    ])
    .await?;
    parse_report(&out)
}

/// Write the list of packages of an image ("cyclonedx" or "spdx-json").
pub async fn export_sbom(
    reference: String,
    format: String,
    dest: std::path::PathBuf,
) -> Result<()> {
    let out = trivy(vec![
        "image".into(),
        "--quiet".into(),
        "--format".into(),
        format,
        "--image-src".into(),
        "docker".into(),
        reference,
    ])
    .await?;
    tokio::fs::write(&dest, out).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse() {
        let json = r#"{
          "Metadata": {"OS": {"Family": "alpine", "Name": "3.19.1"}},
          "Results": [
            {"Target": "alpine (alpine 3.19.1)", "Vulnerabilities": [
              {"VulnerabilityID": "CVE-2024-2", "PkgName": "libssl3", "InstalledVersion": "3.1.4-r5",
               "FixedVersion": "3.1.4-r6", "Severity": "MEDIUM", "Title": "openssl: x",
               "PrimaryURL": "https://avd.aquasec.com/nvd/cve-2024-2"},
              {"VulnerabilityID": "CVE-2024-1", "PkgName": "busybox", "InstalledVersion": "1.36.1-r15",
               "Severity": "CRITICAL"}
            ]},
            {"Target": "app/package-lock.json", "Class": "lang-pkgs"}
          ]
        }"#;
        let r = parse_report(json).unwrap();
        assert_eq!(r.os, "alpine 3.19.1");
        assert_eq!(r.vulnerabilities.len(), 2);
        assert_eq!(r.vulnerabilities[0].id, "CVE-2024-1");
        assert_eq!(r.vulnerabilities[0].fixed, "");
        assert_eq!(r.count(Severity::Medium), 1);
        assert_eq!(r.vulnerabilities[1].target, "alpine (alpine 3.19.1)");
    }
}
