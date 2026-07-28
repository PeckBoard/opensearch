//! Plugin configuration: where the target OpenSearch cluster lives and how to
//! authenticate against it.
//!
//! Three values (`base_url` required; `username` + `password` optional, for
//! clusters with the security plugin enabled) are stored in the plugin's own
//! settings namespace (`peckboard_get/set_plugin_setting`). They get there in
//! one of three ways:
//!
//! - the operator edits them in Peckboard's Settings UI (Plugins → opensearch
//!   → Settings) — the manifest declares the fields, and the form writes the
//!   same settings rows read here;
//! - the operator puts them in Peckboard's `config.json` under
//!   `plugins.opensearch.config` — the plugin's `init` export seeds the
//!   settings from that block on every (re)start, so the file wins; or
//! - a session calls the `opensearch_configure` tool (convenient, but the
//!   password then passes through the chat transcript).

use crate::host::{HostFn, call_host};

/// A ready-to-use target: non-empty `base_url`, optional basic-auth pair.
#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub base_url: String,
    pub username: Option<String>,
    pub password: Option<String>,
}

impl Config {
    /// Absolute URL for an API `path` (which must start with `/`).
    pub fn url(&self, path: &str) -> String {
        format!("{}{}", self.base_url.trim_end_matches('/'), path)
    }

    /// `Authorization: Basic …` header value when credentials are set. A
    /// username with no password authenticates with an empty password (some
    /// proxies use that); no username means no auth header at all.
    pub fn auth_header(&self) -> Option<String> {
        let user = self.username.as_deref()?;
        let pass = self.password.as_deref().unwrap_or("");
        Some(format!(
            "Basic {}",
            b64(format!("{user}:{pass}").as_bytes())
        ))
    }
}

/// Standard (RFC 4648) base64 with padding — enough for the basic-auth
/// header; hand-rolled to keep the dependency tree at serde + the PDK.
pub fn b64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        let idx = [(n >> 18) & 63, (n >> 12) & 63, (n >> 6) & 63, n & 63];
        for (i, &x) in idx.iter().enumerate() {
            if i <= chunk.len() {
                out.push(ALPHABET[x as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Percent-encode one URL path segment (index names, document ids) so ids
/// with `/`, spaces, or non-ASCII cannot change the request path.
pub fn encode_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'*' | b',' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// `password` shortened for echoing back to a session: enough to recognise,
/// never enough to reuse.
pub fn mask_secret(secret: &str) -> String {
    let chars: Vec<char> = secret.chars().collect();
    if chars.len() <= 8 {
        return "****".to_string();
    }
    let head: String = chars[..2].iter().collect();
    format!("{head}…({} chars)", chars.len())
}

/// Load the configuration from plugin settings; a helpful error when the
/// cluster URL is missing.
pub fn load() -> Result<Config, String> {
    let base_url = get_setting("base_url")?.unwrap_or_default();
    if base_url.trim().is_empty() {
        return Err(
            "opensearch is not configured. Set the cluster URL in Settings → Plugins → \
             opensearch, or set base_url (e.g. \"http://localhost:9200\") — plus username and \
             password for a security-enabled cluster — with the opensearch_configure tool, or \
             put them in Peckboard's config.json under plugins.opensearch.config and restart."
                .to_string(),
        );
    }
    let non_empty = |v: Option<String>| v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    Ok(Config {
        base_url: base_url.trim().to_string(),
        username: non_empty(get_setting("username")?),
        password: non_empty(get_setting("password")?),
    })
}

pub fn get_setting(key: &str) -> Result<Option<String>, String> {
    let out = call_host(HostFn::GetPluginSetting, &serde_json::json!({ "key": key }))?;
    Ok(match out.get("value") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(s)) => Some(s.clone()),
        // Tolerate a non-string value (e.g. hand-edited): keep its JSON text.
        Some(v) => Some(v.to_string()),
    })
}

pub fn set_setting(key: &str, value: &str) -> Result<(), String> {
    call_host(
        HostFn::SetPluginSetting,
        &serde_json::json!({ "key": key, "value": value }),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(base: &str, user: Option<&str>, pass: Option<&str>) -> Config {
        Config {
            base_url: base.to_string(),
            username: user.map(str::to_string),
            password: pass.map(str::to_string),
        }
    }

    #[test]
    fn url_joins_without_double_slash() {
        assert_eq!(
            cfg("http://localhost:9200", None, None).url("/_cluster/health"),
            "http://localhost:9200/_cluster/health"
        );
        assert_eq!(
            cfg("http://localhost:9200/", None, None).url("/logs/_search"),
            "http://localhost:9200/logs/_search"
        );
    }

    #[test]
    fn b64_matches_rfc4648_vectors() {
        assert_eq!(b64(b""), "");
        assert_eq!(b64(b"f"), "Zg==");
        assert_eq!(b64(b"fo"), "Zm8=");
        assert_eq!(b64(b"foo"), "Zm9v");
        assert_eq!(b64(b"foob"), "Zm9vYg==");
        assert_eq!(b64(b"fooba"), "Zm9vYmE=");
        assert_eq!(b64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn auth_header_is_standard_basic() {
        // Classic RFC 7617 example pair.
        let c = cfg("http://x", Some("Aladdin"), Some("open sesame"));
        assert_eq!(
            c.auth_header().unwrap(),
            "Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ=="
        );
        assert_eq!(cfg("http://x", None, Some("p")).auth_header(), None);
        // Username without password → empty password, not no auth.
        assert_eq!(
            cfg("http://x", Some("u"), None).auth_header().unwrap(),
            format!("Basic {}", b64(b"u:"))
        );
    }

    #[test]
    fn segment_encoding_neutralises_separators() {
        assert_eq!(encode_segment("logs-2026.07"), "logs-2026.07");
        assert_eq!(encode_segment("a/b c%"), "a%2Fb%20c%25");
        assert_eq!(encode_segment("naïve"), "na%C3%AFve");
        // `*` and `,` stay literal: index patterns and lists rely on them.
        assert_eq!(encode_segment("logs-*,metrics-*"), "logs-*,metrics-*");
    }

    #[test]
    fn secret_masking_never_leaks() {
        assert_eq!(mask_secret("admin"), "****");
        let masked = mask_secret("correct-horse-battery");
        assert!(masked.starts_with("co"), "{masked}");
        assert!(!masked.contains("battery"), "{masked}");
    }
}
