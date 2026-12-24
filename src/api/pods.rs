//! Podman pods, through the libpod API.

use super::*;

#[derive(Debug, Clone)]
pub struct Pod {
    pub id: String,
    pub name: String,
    /// "Running", "Exited", "Degraded", "Paused", "Created"…
    pub status: String,
    pub infra_id: String,
    pub containers: Vec<String>,
}

impl Pod {
    pub fn status_class(&self) -> &'static str {
        match self.status.to_lowercase().as_str() {
            "running" => "status-running",
            "degraded" | "paused" => "status-paused",
            _ => "status-exited",
        }
    }

    pub fn is_running(&self) -> bool {
        matches!(self.status.to_lowercase().as_str(), "running" | "degraded")
    }
}

const LIBPOD: &str = "/v4.0.0/libpod";

pub async fn list_pods() -> Result<Vec<Pod>> {
    let (status, body) = raw_request("GET", &format!("{LIBPOD}/pods/json"), None).await?;
    if status != 200 {
        return Err(anyhow!(error_message(status, &body)));
    }
    let v: serde_json::Value = serde_json::from_str(&body)?;
    Ok(v.as_array()
        .map(|a| {
            a.iter()
                .map(|p| Pod {
                    id: p["Id"].as_str().unwrap_or_default().to_string(),
                    name: p["Name"].as_str().unwrap_or_default().to_string(),
                    status: p["Status"].as_str().unwrap_or_default().to_string(),
                    infra_id: p["InfraId"].as_str().unwrap_or_default().to_string(),
                    containers: p["Containers"]
                        .as_array()
                        .map(|c| {
                            c.iter()
                                .filter_map(|c| c["Id"].as_str().map(String::from))
                                .collect()
                        })
                        .unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PodAction {
    Start,
    Stop,
    Restart,
    Remove,
}

pub async fn pod_action(id: String, action: PodAction) -> Result<()> {
    let (method, path) = match action {
        PodAction::Start => ("POST", format!("{LIBPOD}/pods/{id}/start")),
        PodAction::Stop => ("POST", format!("{LIBPOD}/pods/{id}/stop")),
        PodAction::Restart => ("POST", format!("{LIBPOD}/pods/{id}/restart")),
        PodAction::Remove => ("DELETE", format!("{LIBPOD}/pods/{id}?force=true")),
    };
    let (status, body) = raw_request(method, &path, None).await?;
    // 304: already in that state.
    if (200..300).contains(&status) || status == 304 {
        Ok(())
    } else {
        Err(anyhow!(error_message(status, &body)))
    }
}
