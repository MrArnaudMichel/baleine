//! Registry credentials: logging in and out, and finding the credentials of
//! an image for pulls and pushes.
//!
//! Credentials are looked up, in order, in:
//! 1. the user's keyring, where Baleine stores its own logins (through the
//!    Secret portal inside the Flatpak);
//! 2. `~/.docker/config.json`: inline `auths`, then `credHelpers` and
//!    `credsStore` (the `docker-credential-*` helper runs on the host);
//! 3. Podman's `auth.json` (`$XDG_RUNTIME_DIR/containers/`, `~/.config/containers/`).

use super::*;
use bollard::auth::DockerCredentials;

/// The key Docker uses for Docker Hub in config.json.
pub const DOCKER_HUB: &str = "https://index.docker.io/v1/";

const KEYRING_APP: &str = "fr.arnaudmichel.baleine";

/// The registry of an image reference ("ghcr.io", "localhost:5000"), or
/// [`DOCKER_HUB`].
pub fn registry_of(image: &str) -> String {
    match image.split_once('/') {
        Some((first, _)) if first.contains('.') || first.contains(':') || first == "localhost" => {
            first.to_string()
        }
        _ => DOCKER_HUB.to_string(),
    }
}

/// Normalize what a user types as a server ("docker.io", "https://ghcr.io/")
/// to the key used in credential stores.
pub fn normalize_server(server: &str) -> String {
    let s = server
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/');
    match s {
        "" | "docker.io" | "index.docker.io" | "index.docker.io/v1" | "registry-1.docker.io" => {
            DOCKER_HUB.to_string()
        }
        other => other.to_string(),
    }
}

/// A human name for a registry key.
pub fn server_label(server: &str) -> String {
    if server == DOCKER_HUB {
        "Docker Hub".into()
    } else {
        server.to_string()
    }
}

#[derive(Debug, Clone)]
pub struct Login {
    pub server: String,
    pub username: String,
    /// Where the credentials come from: "keyring", "docker" or "podman".
    pub source: &'static str,
}

fn attributes(server: &str) -> [(&'static str, String); 2] {
    [
        ("application", KEYRING_APP.into()),
        ("registry", server.into()),
    ]
}

async fn keyring() -> Result<oo7::Keyring> {
    let k = oo7::Keyring::new()
        .await
        .map_err(|e| anyhow!("cannot open the keyring: {e}"))?;
    let _ = k.unlock().await;
    Ok(k)
}

async fn keyring_credentials(server: &str) -> Option<(String, String)> {
    let k = keyring().await.ok()?;
    let item = k
        .search_items(&attributes(server))
        .await
        .ok()?
        .into_iter()
        .next()?;
    let username = item.attributes().await.ok()?.get("username")?.clone();
    let secret = item.secret().await.ok()?;
    Some((username, secret.as_str()?.to_string()))
}

fn read_json(path: &std::path::Path) -> Option<serde_json::Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn docker_config() -> Option<serde_json::Value> {
    let dir = std::env::var_os("DOCKER_CONFIG")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join(".docker")))?;
    read_json(&dir.join("config.json"))
}

fn podman_auth_files() -> Vec<std::path::PathBuf> {
    let mut v = Vec::new();
    if let Some(p) = std::env::var_os("REGISTRY_AUTH_FILE") {
        v.push(p.into());
    }
    if let Some(rt) = std::env::var_os("XDG_RUNTIME_DIR") {
        v.push(std::path::Path::new(&rt).join("containers/auth.json"));
    }
    if let Some(home) = std::env::var_os("HOME") {
        v.push(std::path::Path::new(&home).join(".config/containers/auth.json"));
    }
    v
}

/// Look `server` up in an `auths` object, accepting the usual spellings.
fn inline_auth(auths: &serde_json::Value, server: &str) -> Option<(String, String)> {
    let candidates = if server == DOCKER_HUB {
        vec![
            DOCKER_HUB,
            "docker.io",
            "index.docker.io",
            "registry-1.docker.io",
        ]
    } else {
        vec![server]
    };
    for key in candidates {
        for k in [key.to_string(), format!("https://{key}")] {
            if let Some(auth) = auths[&k]["auth"].as_str() {
                let decoded = String::from_utf8(gtk::glib::base64_decode(auth)).ok()?;
                let (user, pass) = decoded.split_once(':')?;
                return Some((user.to_string(), pass.to_string()));
            }
        }
    }
    None
}

/// Ask a `docker-credential-<helper>` for the credentials of `server`.
async fn helper_credentials(helper: &str, server: &str) -> Option<(String, String)> {
    if !helper
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    let cmd = format!(
        "printf '%s' {} | docker-credential-{helper} get",
        crate::engine::shell_quote(server)
    );
    let out = crate::engine::host_command(cmd).await.ok()?;
    let v: serde_json::Value = serde_json::from_str(out.trim()).ok()?;
    let user = v["Username"].as_str()?.to_string();
    let secret = v["Secret"].as_str()?.to_string();
    (!secret.is_empty()).then_some((user, secret))
}

async fn find(server: &str) -> Option<((String, String), &'static str)> {
    if let Some(c) = keyring_credentials(server).await {
        return Some((c, "keyring"));
    }
    if let Some(cfg) = docker_config() {
        if let Some(c) = inline_auth(&cfg["auths"], server) {
            return Some((c, "docker"));
        }
        let helper = cfg["credHelpers"][server]
            .as_str()
            .or_else(|| cfg["credsStore"].as_str());
        if let Some(helper) = helper
            && let Some(c) = helper_credentials(helper, server).await
        {
            return Some((c, "docker"));
        }
    }
    for f in podman_auth_files() {
        if let Some(c) = read_json(&f).and_then(|v| inline_auth(&v["auths"], server)) {
            return Some((c, "podman"));
        }
    }
    None
}

/// Credentials for pulling or pushing `image`, if any are known.
pub async fn credentials_for(image: &str) -> Option<DockerCredentials> {
    let server = registry_of(image);
    let ((username, password), _) = find(&server).await?;
    Some(DockerCredentials {
        username: Some(username),
        password: Some(password),
        serveraddress: Some(server),
        ..Default::default()
    })
}

/// Registries with known credentials, Baleine's logins first.
pub async fn logins() -> Result<Vec<Login>> {
    let mut out: Vec<Login> = Vec::new();
    if let Ok(k) = keyring().await
        && let Ok(items) = k.search_items(&[("application", KEYRING_APP)]).await
    {
        for item in items {
            if let Ok(a) = item.attributes().await
                && let (Some(server), Some(username)) = (a.get("registry"), a.get("username"))
            {
                out.push(Login {
                    server: server.clone(),
                    username: username.clone(),
                    source: "keyring",
                });
            }
        }
    }
    let mut others: Vec<(String, &'static str, serde_json::Value)> = Vec::new();
    if let Some(cfg) = docker_config() {
        others.push((String::new(), "docker", cfg["auths"].clone()));
    }
    for f in podman_auth_files() {
        if let Some(v) = read_json(&f) {
            others.push((String::new(), "podman", v["auths"].clone()));
        }
    }
    for (_, source, auths) in others {
        let Some(map) = auths.as_object() else {
            continue;
        };
        for key in map.keys() {
            let server = normalize_server(key);
            if out.iter().any(|l| l.server == server) {
                continue;
            }
            let username = inline_auth(&auths, key).map(|(u, _)| u).unwrap_or_default();
            out.push(Login {
                server,
                username,
                source,
            });
        }
    }
    Ok(out)
}

/// Check the credentials with the engine (POST /auth), then store them in
/// the keyring.
pub async fn login(server: String, username: String, password: String) -> Result<()> {
    let server = normalize_server(&server);
    check_auth(&server, &username, &password).await?;
    let k = keyring().await?;
    let mut attrs: Vec<(&str, String)> = attributes(&server).into();
    attrs.push(("username", username.clone()));
    let attrs: HashMap<&str, String> = attrs.into_iter().collect();
    k.create_item(
        &format!("Baleine: {} ({username})", server_label(&server)),
        &attrs,
        password,
        true,
    )
    .await
    .map_err(|e| anyhow!("cannot store the credentials in the keyring: {e}"))?;
    Ok(())
}

pub async fn logout(server: String) -> Result<()> {
    keyring()
        .await?
        .delete(&attributes(&server))
        .await
        .map_err(|e| anyhow!("cannot remove the credentials: {e}"))
}

/// `POST /auth` on the engine. bollard has no wrapper for it, so the request
/// is written by hand; it is only possible on Unix sockets, otherwise the
/// credentials are checked at the first pull or push.
async fn check_auth(server: &str, username: &str, password: &str) -> Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let Some(socket) = crate::engine::current_socket() else {
        return Ok(());
    };
    let body = serde_json::json!({
        "username": username,
        "password": password,
        "serveraddress": server,
    })
    .to_string();
    let request = format!(
        "POST /auth HTTP/1.1\r\nHost: docker\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let mut stream = tokio::net::UnixStream::connect(&socket).await?;
    stream.write_all(request.as_bytes()).await?;
    let mut response = Vec::new();
    tokio::time::timeout(
        std::time::Duration::from_secs(30),
        stream.read_to_end(&mut response),
    )
    .await
    .map_err(|_| anyhow!("the registry did not answer"))??;
    let response = String::from_utf8_lossy(&response);
    let status: u16 = response
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    if (200..300).contains(&status) {
        return Ok(());
    }
    let message = response
        .split("\r\n\r\n")
        .nth(1)
        .and_then(|b| {
            // The body may be chunked: take the JSON object in it.
            let start = b.find('{')?;
            let end = b.rfind('}')?;
            serde_json::from_str::<serde_json::Value>(&b[start..=end]).ok()
        })
        .and_then(|v| v["message"].as_str().map(String::from))
        .unwrap_or_else(|| format!("HTTP {status}"));
    Err(anyhow!("login failed: {message}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registries() {
        assert_eq!(registry_of("nginx"), DOCKER_HUB);
        assert_eq!(registry_of("library/nginx"), DOCKER_HUB);
        assert_eq!(registry_of("ghcr.io/o/a"), "ghcr.io");
        assert_eq!(registry_of("localhost:5000/a"), "localhost:5000");
        assert_eq!(normalize_server("docker.io"), DOCKER_HUB);
        assert_eq!(normalize_server("https://ghcr.io/"), "ghcr.io");
    }

    #[test]
    fn inline() {
        let auths = serde_json::json!({
            "https://index.docker.io/v1/": {"auth": gtk::glib::base64_encode(b"me:pw").to_string()},
            "quay.io": {"auth": gtk::glib::base64_encode(b"q:s").to_string()},
        });
        assert_eq!(
            inline_auth(&auths, DOCKER_HUB),
            Some(("me".into(), "pw".into()))
        );
        assert_eq!(
            inline_auth(&auths, "quay.io"),
            Some(("q".into(), "s".into()))
        );
        assert_eq!(inline_auth(&auths, "ghcr.io"), None);
    }
}
