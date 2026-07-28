//! Peckboard opensearch plugin (WASM / Extism).
//!
//! Exposes an [OpenSearch] cluster's REST API to Peckboard sessions as MCP
//! tools, via the `mcp.tool.invoke` hook:
//!
//! - **opensearch_status** — configuration + connectivity + cluster health.
//! - **opensearch_indices** — compact `_cat/indices` listing.
//! - **opensearch_search** — `_search` with query DSL or a Lucene `q` string.
//! - **opensearch_get_doc / index_doc / delete_doc** — document CRUD.
//! - **opensearch_request** — raw REST escape hatch (mappings, bulk, cat, …).
//! - **opensearch_configure** — set `base_url` / credentials, verify by ping.
//!
//! Unlike the nginx-manager/kaiad-manager MCP bridges, the remote end here is
//! a plain REST API — no MCP session dance, every call is stateless. Outbound
//! HTTP happens through the `peckboard_http_request` host function — gated on
//! the `http_request` permission, which exists so plugins can reach
//! self-hosted services on private networks; the operator grants it at
//! install. Also speaks to Elasticsearch-compatible clusters.
//!
//! [OpenSearch]: https://opensearch.org
//!
//! ## Plugin interface
//!
//! Core expects four exports (`peckboard/src/plugin/manager.rs`):
//! - `manifest` — declares the hook handled and the MCP tools provided.
//! - `init` — called once on load with the plugin's config block; seeds
//!   `base_url` / `username` / `password` plugin settings from it when present.
//! - `handle` — called per hook with `{ "hook", "payload" }`; returns a Verdict.
//! - `shutdown` — no-op (no remote session state to tear down).

#![cfg_attr(not(target_arch = "wasm32"), allow(dead_code, unused_imports))]

mod client;
mod config;
mod host;
mod manifest;
mod tools;

use serde::Deserialize;

#[cfg(target_arch = "wasm32")]
mod entry {
    use super::*;
    use extism_pdk::*;

    #[plugin_fn]
    pub fn manifest() -> FnResult<String> {
        Ok(crate::manifest::manifest_json())
    }

    #[plugin_fn]
    pub fn init(config: String) -> FnResult<String> {
        Ok(crate::init_impl(&config))
    }

    #[plugin_fn]
    pub fn shutdown() -> FnResult<String> {
        Ok(serde_json::json!({ "ok": true }).to_string())
    }

    #[plugin_fn]
    pub fn handle(input: String) -> FnResult<String> {
        let call: HookCall = serde_json::from_str(&input)?;
        match call.hook.as_str() {
            "mcp.tool.invoke" => Ok(handle_invoke(call.payload)),
            _ => Ok(skip()),
        }
    }
}

/// Seed `base_url` / `username` / `password` settings from the operator's
/// config block (`plugins.opensearch.config` in Peckboard's config.json). The
/// file wins over values set earlier via `opensearch_configure` — it is
/// re-applied on every load, so operators can rotate credentials by editing
/// one place.
fn init_impl(config: &str) -> String {
    let mut seeded = Vec::new();
    if let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(config) {
        for key in ["base_url", "username", "password"] {
            if let Some(v) = map.get(key).and_then(|v| v.as_str())
                && !v.trim().is_empty()
                && config::set_setting(key, v.trim()).is_ok()
            {
                seeded.push(key);
            }
        }
    }
    serde_json::json!({ "ok": true, "seeded": seeded }).to_string()
}

/// The `{ "hook", "payload" }` envelope core passes to `handle`.
#[derive(Debug, Deserialize)]
struct HookCall {
    hook: String,
    #[serde(default)]
    payload: serde_json::Value,
}

/// Dispatch an `mcp.tool.invoke` to the right tool. A tool's `Err` becomes a
/// `Verdict::Cancel` (surfaced to the worker as an MCP tool error); an unknown
/// tool is also a Cancel. Success is a `Verdict::Allow` carrying the value.
fn handle_invoke(payload: serde_json::Value) -> String {
    let tool = payload
        .get("tool")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let args = payload
        .get("arguments")
        .cloned()
        .unwrap_or(serde_json::Value::Null);

    let result: Result<serde_json::Value, String> = match tool.as_str() {
        "opensearch_status" => tools::status_tool(args),
        "opensearch_indices" => tools::indices_tool(args),
        "opensearch_search" => tools::search_tool(args),
        "opensearch_get_doc" => tools::get_doc_tool(args),
        "opensearch_index_doc" => tools::index_doc_tool(args),
        "opensearch_delete_doc" => tools::delete_doc_tool(args),
        "opensearch_request" => tools::request_tool(args),
        "opensearch_configure" => tools::configure_tool(args),
        other => return cancel(&format!("opensearch does not provide tool '{other}'")),
    };

    match result {
        Ok(value) => allow(value),
        Err(reason) => cancel(&reason),
    }
}

// ── Verdict helpers (mirror core's `Verdict` enum) ────────────────────

fn allow(value: serde_json::Value) -> String {
    serde_json::json!({ "verdict": "allow", "payload": value }).to_string()
}

fn cancel(reason: &str) -> String {
    serde_json::json!({ "verdict": "cancel", "reason": reason }).to_string()
}

fn skip() -> String {
    serde_json::json!({ "verdict": "skip" }).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_tool_is_cancelled() {
        let out =
            handle_invoke(serde_json::json!({ "tool": "opensearch_frobnicate", "arguments": {} }));
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["verdict"], "cancel");
        assert!(
            v["reason"]
                .as_str()
                .unwrap()
                .contains("opensearch_frobnicate"),
            "{out}"
        );
    }

    #[test]
    fn bad_arguments_cancel_with_reason_not_trap() {
        // No host functions exist off-wasm, so only argument validation that
        // fails BEFORE config::load may run here — which is exactly what
        // these assert.
        let out = handle_invoke(serde_json::json!({
            "tool": "opensearch_search", "arguments": { "q": "x" }
        }));
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["verdict"], "cancel");
        assert!(
            v["reason"]
                .as_str()
                .unwrap()
                .contains("'index' is required"),
            "{out}"
        );

        let out = handle_invoke(serde_json::json!({
            "tool": "opensearch_request", "arguments": { "path": "no-slash" }
        }));
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["verdict"], "cancel");
        assert!(
            v["reason"]
                .as_str()
                .unwrap()
                .contains("must start with '/'"),
            "{out}"
        );
    }

    #[test]
    fn verdict_helpers_shape() {
        let a: serde_json::Value =
            serde_json::from_str(&allow(serde_json::json!({ "x": 1 }))).unwrap();
        assert_eq!(a["verdict"], "allow");
        assert_eq!(a["payload"]["x"], 1);
        let c: serde_json::Value = serde_json::from_str(&cancel("nope")).unwrap();
        assert_eq!(c["verdict"], "cancel");
        assert_eq!(c["reason"], "nope");
        let s: serde_json::Value = serde_json::from_str(&skip()).unwrap();
        assert_eq!(s["verdict"], "skip");
    }
}
