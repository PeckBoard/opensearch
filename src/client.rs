//! Minimal OpenSearch REST client over the host's `http-request` function.
//!
//! One exchange = [`request`]: build headers (JSON accept/content-type,
//! optional basic auth), one host call, parse the body as JSON (with a
//! non-JSON fallback), and translate transport-level failures. HTTP-level
//! errors are left to [`expect_2xx`] so tools that care about a 404 (e.g.
//! `opensearch_get_doc`) can read it before erroring.

use crate::config::Config;
use crate::host::{HostFn, call_host};

/// Per-exchange timeout. Searches and cat APIs are fast; generous enough for
/// a slow aggregation. The host clamps to its own 120 s ceiling.
const TIMEOUT_SECS: u64 = 60;

/// What one HTTP exchange with the cluster produced.
pub struct Reply {
    pub status: u16,
    pub body: serde_json::Value,
}

/// Perform `method path` against the configured cluster with an optional JSON
/// body. A non-JSON response body (rare: some errors, empty replies) comes
/// back as `{"text": …}` / `null` rather than failing.
pub fn request(
    cfg: &Config,
    method: &str,
    path: &str,
    body: Option<&serde_json::Value>,
) -> Result<Reply, String> {
    let mut headers = serde_json::json!({ "accept": "application/json" });
    if body.is_some() {
        headers["content-type"] = "application/json".into();
    }
    if let Some(auth) = cfg.auth_header() {
        headers["authorization"] = auth.into();
    }
    let mut req = serde_json::json!({
        "url": cfg.url(path),
        "method": method,
        "headers": headers,
        "timeout_secs": TIMEOUT_SECS,
    });
    if let Some(b) = body {
        req["body"] = b.to_string().into();
    }
    let out = call_host(HostFn::HttpRequest, &req)
        .map_err(|e| format!("could not reach OpenSearch at {}: {e}", cfg.base_url))?;

    let status = out.get("status").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
    let raw = out.get("body").and_then(|v| v.as_str()).unwrap_or_default();
    Ok(Reply {
        status,
        body: parse_body(raw),
    })
}

/// Body → JSON, tolerating empty and non-JSON replies.
fn parse_body(raw: &str) -> serde_json::Value {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return serde_json::Value::Null;
    }
    serde_json::from_str(trimmed)
        .unwrap_or_else(|_| serde_json::json!({ "text": snippet(trimmed) }))
}

/// Fail unless the reply is 2xx, turning OpenSearch's error envelope
/// (`{"error":{"type","reason"},"status"}`) into a readable message.
pub fn expect_2xx(reply: Reply, doing: &str) -> Result<serde_json::Value, String> {
    if (200..300).contains(&reply.status) {
        return Ok(reply.body);
    }
    Err(error_text(&reply, doing))
}

/// Human-readable failure line for a non-2xx [`Reply`].
pub fn error_text(reply: &Reply, doing: &str) -> String {
    if reply.status == 401 || reply.status == 403 {
        return format!(
            "OpenSearch rejected the credentials while {doing} (HTTP {}). Check username/password \
             (an operator updates them in Settings → Plugins → opensearch) and the user's \
             permissions.",
            reply.status
        );
    }
    let detail = reply
        .body
        .get("error")
        .map(|e| {
            let reason = e.get("reason").and_then(|r| r.as_str()).unwrap_or("");
            let kind = e.get("type").and_then(|t| t.as_str()).unwrap_or("");
            match (kind.is_empty(), reason.is_empty()) {
                (false, false) => format!("{kind}: {reason}"),
                (false, true) => kind.to_string(),
                (true, false) => reason.to_string(),
                // e.g. security-plugin errors where `error` is a plain string.
                (true, true) => e.as_str().unwrap_or_default().to_string(),
            }
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| snippet(&reply.body.to_string()));
    format!(
        "OpenSearch returned HTTP {} while {doing}: {detail}",
        reply.status
    )
}

/// First ~300 chars, for error messages that quote a body.
fn snippet(s: &str) -> String {
    let mut t: String = s.chars().take(300).collect();
    if t.len() < s.len() {
        t.push('…');
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(status: u16, body: serde_json::Value) -> Reply {
        Reply { status, body }
    }

    #[test]
    fn parse_body_handles_json_empty_and_text() {
        assert_eq!(parse_body("{\"ok\":1}")["ok"], 1);
        assert_eq!(parse_body("  "), serde_json::Value::Null);
        assert_eq!(parse_body("Unauthorized")["text"], "Unauthorized");
    }

    #[test]
    fn error_text_unwraps_opensearch_envelope() {
        let e = error_text(
            &reply(
                404,
                serde_json::json!({
                    "error": {"type": "index_not_found_exception",
                              "reason": "no such index [nope]"},
                    "status": 404
                }),
            ),
            "searching 'nope'",
        );
        assert!(e.contains("HTTP 404"), "{e}");
        assert!(
            e.contains("index_not_found_exception: no such index [nope]"),
            "{e}"
        );
    }

    #[test]
    fn error_text_hints_credentials_on_401() {
        let e = error_text(&reply(401, serde_json::Value::Null), "checking status");
        assert!(e.contains("credentials"), "{e}");
        assert!(e.contains("Settings"), "{e}");
    }

    #[test]
    fn error_text_takes_plain_string_error() {
        // The security plugin can answer with {"error": "..."} (a string).
        let e = error_text(
            &reply(400, serde_json::json!({ "error": "Invalid request" })),
            "doing x",
        );
        assert!(e.contains("Invalid request"), "{e}");
    }

    #[test]
    fn expect_2xx_passes_success_through() {
        let v = expect_2xx(reply(200, serde_json::json!({ "took": 3 })), "searching").unwrap();
        assert_eq!(v["took"], 3);
        assert!(expect_2xx(reply(500, serde_json::Value::Null), "x").is_err());
    }
}
