//! Networks.

use super::*;

#[derive(Debug, Clone)]
pub struct NetworkItem {
    pub id: String,
    pub name: String,
    pub driver: String,
    #[allow(dead_code)]
    pub scope: String,
    pub subnet: String,
    pub gateway: String,
    pub internal: bool,
    #[allow(dead_code)]
    pub created: i64,
    pub containers: Vec<String>,
}

impl NetworkItem {
    pub fn is_builtin(&self) -> bool {
        matches!(self.name.as_str(), "bridge" | "host" | "none" | "podman")
    }
}

pub async fn list_networks() -> Result<Vec<NetworkItem>> {
    let d = docker()?;
    let nets = d.list_networks(None::<qp::ListNetworksOptions>).await?;
    let containers = d
        .list_containers(Some(qp::ListContainersOptions {
            all: true,
            ..Default::default()
        }))
        .await?;
    let mut out: Vec<NetworkItem> = nets
        .into_iter()
        .map(|n| {
            let name = n.name.unwrap_or_default();
            let net_id = n.id.clone().unwrap_or_default();
            let cfg = n
                .ipam
                .and_then(|i| i.config)
                .and_then(|c| c.into_iter().next());
            let members = containers
                .iter()
                .filter(|c| {
                    c.network_settings
                        .as_ref()
                        .and_then(|s| s.networks.as_ref())
                        .map(|m| {
                            m.contains_key(&name)
                                || (!net_id.is_empty()
                                    && m.values()
                                        .any(|e| e.network_id.as_deref() == Some(net_id.as_str())))
                        })
                        .unwrap_or(false)
                })
                .filter_map(|c| {
                    c.names
                        .as_ref()
                        .and_then(|n| n.first())
                        .map(|n| n.trim_start_matches('/').to_string())
                })
                .collect();
            NetworkItem {
                id: n.id.unwrap_or_default(),
                driver: n.driver.unwrap_or_default(),
                scope: n.scope.unwrap_or_default(),
                subnet: cfg
                    .as_ref()
                    .and_then(|c| c.subnet.clone())
                    .unwrap_or_default(),
                gateway: cfg
                    .as_ref()
                    .and_then(|c| c.gateway.clone())
                    .unwrap_or_default(),
                internal: n.internal.unwrap_or(false),
                created: n
                    .created
                    .as_deref()
                    .map(crate::format::parse_date)
                    .unwrap_or(0),
                containers: members,
                name,
            }
        })
        .collect();
    out.sort_by(|a, b| {
        b.is_builtin()
            .cmp(&a.is_builtin())
            .then(a.name.cmp(&b.name))
    });
    Ok(out)
}

pub async fn create_network(
    name: String,
    driver: String,
    subnet: String,
    gateway: String,
    internal: bool,
) -> Result<()> {
    let ipam = if subnet.is_empty() {
        None
    } else {
        Some(Ipam {
            config: Some(vec![IpamConfig {
                subnet: Some(subnet),
                gateway: if gateway.is_empty() {
                    None
                } else {
                    Some(gateway)
                },
                ..Default::default()
            }]),
            ..Default::default()
        })
    };
    docker()?
        .create_network(NetworkCreateRequest {
            name,
            driver: if driver.is_empty() {
                None
            } else {
                Some(driver)
            },
            internal: Some(internal),
            ipam,
            ..Default::default()
        })
        .await?;
    Ok(())
}

pub async fn remove_network(id: String) -> Result<()> {
    docker()?.remove_network(&id).await?;
    Ok(())
}

pub async fn prune_networks() -> Result<usize> {
    let r = docker()?
        .prune_networks(None::<qp::PruneNetworksOptions>)
        .await?;
    Ok(r.networks_deleted.map(|v| v.len()).unwrap_or(0))
}

pub async fn connect_network(network: String, container: String) -> Result<()> {
    docker()?
        .connect_network(
            &network,
            NetworkConnectRequest {
                container,
                ..Default::default()
            },
        )
        .await?;
    Ok(())
}

pub async fn disconnect_network(network: String, container: String) -> Result<()> {
    docker()?
        .disconnect_network(
            &network,
            NetworkDisconnectRequest {
                container,
                force: Some(true),
            },
        )
        .await?;
    Ok(())
}

pub async fn inspect_network_json(id: String) -> Result<String> {
    let v = docker()?
        .inspect_network(&id, None::<qp::InspectNetworkOptions>)
        .await?;
    Ok(serde_json::to_string_pretty(&v)?)
}
