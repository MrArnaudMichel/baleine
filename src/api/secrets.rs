//! Secrets (Podman, or Docker in Swarm mode) and configs (Docker Swarm).
//! Values are written once: the engine never gives secrets back.

use super::*;
use base64::Engine as _;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretKind {
    Secret,
    Config,
}

#[derive(Debug, Clone)]
pub struct SecretItem {
    pub id: String,
    pub name: String,
    pub created: i64,
    pub kind: SecretKind,
}

/// What the engine can store: (secrets, configs). Podman keeps secrets
/// without Swarm, but has no configs.
pub async fn secrets_support(podman: bool) -> Result<(bool, bool)> {
    let d = docker()?;
    let info = d.info().await?;
    let manager = info.swarm.as_ref().is_some_and(|s| {
        s.local_node_state == Some(LocalNodeState::ACTIVE) && s.control_available == Some(true)
    });
    Ok((manager || podman, manager))
}

pub async fn list_secrets(kind: SecretKind) -> Result<Vec<SecretItem>> {
    let d = docker()?;
    let mut out: Vec<SecretItem> = match kind {
        SecretKind::Secret => d
            .list_secrets(None::<qp::ListSecretsOptions>)
            .await?
            .into_iter()
            .map(|s| SecretItem {
                id: s.id.unwrap_or_default(),
                name: s.spec.and_then(|s| s.name).unwrap_or_default(),
                created: s
                    .created_at
                    .as_deref()
                    .map(crate::format::parse_date)
                    .unwrap_or(0),
                kind,
            })
            .collect(),
        SecretKind::Config => d
            .list_configs(None::<qp::ListConfigsOptions>)
            .await?
            .into_iter()
            .map(|s| SecretItem {
                id: s.id.unwrap_or_default(),
                name: s.spec.and_then(|s| s.name).unwrap_or_default(),
                created: s
                    .created_at
                    .as_deref()
                    .map(crate::format::parse_date)
                    .unwrap_or(0),
                kind,
            })
            .collect(),
    };
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

pub async fn create_secret(kind: SecretKind, name: String, value: Vec<u8>) -> Result<String> {
    let d = docker()?;
    let data = Some(base64::engine::general_purpose::STANDARD.encode(value));
    let id = match kind {
        SecretKind::Secret => {
            d.create_secret(SecretSpec {
                name: Some(name),
                data,
                ..Default::default()
            })
            .await?
            .id
        }
        SecretKind::Config => {
            d.create_config(ConfigSpec {
                name: Some(name),
                data,
                ..Default::default()
            })
            .await?
            .id
        }
    };
    Ok(id)
}

pub async fn remove_secret(kind: SecretKind, id: String) -> Result<()> {
    let d = docker()?;
    match kind {
        SecretKind::Secret => d.delete_secret(&id).await?,
        SecretKind::Config => d.delete_config(&id).await?,
    }
    Ok(())
}

/// The content of a config (configs, unlike secrets, can be read).
pub async fn config_content(id: String) -> Result<String> {
    let c = docker()?.inspect_config(&id).await?;
    let data = c.spec.and_then(|s| s.data).unwrap_or_default();
    let bytes = base64::engine::general_purpose::STANDARD.decode(data)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}
