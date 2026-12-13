//! Peckboard opensearch plugin (WebAssembly component).
//!
//! Exposes an [OpenSearch] cluster's REST API to Peckboard sessions as MCP
//! tools, via the `mcp.tool.invoke` hook:
//!
//! - **opensearch_status** — configuration + connectivity + cluster health.
//! - **opensearch_indices** — compact `_cat/indices` listing.
//! - **opensearch_search** — `_search` with query DSL or a Lucene `q` string.
//! - **opensearch_get_doc / index_doc / delete_doc** — document CRUD.
//! - **opensearch_request** — raw REST escape hatch (mappings, bulk, cat, …).
//! - **opensearch_configure** — answers where to configure the connection
//!   (Settings); a plugin cannot write `base_url` or the password.
//!
//! Unlike the nginx-manager/kaiad-manager MCP bridges, the remote end here is
//! a plain REST API — no MCP session dance, every call is stateless. Outbound
//! HTTP goes through the host's `http-request`, granted for the origin in
//! setting `base_url` only (LAN and loopback allowed for self-hosted
//! clusters). Also speaks to Elasticsearch-compatible clusters.
//!
//! [OpenSearch]: https://opensearch.org
//!
//! ## Plugin interface
//!
//! The component exports `handle` (`peckboard-plugin-sdk`; `manifest.json`
//! is packed into the component by `peck-plugin pack`): one hook delivery,
//! returning a verdict. No state to set up or tear down.

#![cfg_attr(not(target_arch = "wasm32"), allow(dead_code, unused_imports))]

mod client;
mod config;
mod host;
#[cfg(test)]
mod manifest;
mod tools;

use peckboard_plugin_sdk::Verdict;

#[cfg(target_arch = "wasm32")]
mod entry {
    use peckboard_plugin_sdk::{Plugin, export_plugin};

    struct OpenSearch;

    impl Plugin for OpenSearch {
        fn handle(hook: String, payload: String) -> Result<String, String> {
            Ok(super::dispatch_hook(&hook, &payload))
        }
    }

    export_plugin!(OpenSearch);
}

/// Route one hook delivery. Only `mcp.tool.invoke` is subscribed; anything
/// else is skipped.
fn dispatch_hook(hook: &str, payload: &str) -> String {
    match hook {
        "mcp.tool.invoke" => match serde_json::from_str(payload) {
            Ok(payload) => handle_invoke(payload),
            Err(e) => cancel(&format!("invalid hook payload: {e}")),
        },
        _ => Verdict::skip().to_json(),
    }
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
        Ok(value) => Verdict::allow_with(value).to_json(),
        Err(reason) => cancel(&reason),
    }
}

fn cancel(reason: &str) -> String {
    Verdict::cancel(reason).to_json()
}

#[cfg(test)]
mod tests {
    use super::*;
    use peckboard_plugin_sdk::host::mock;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn verdict(out: &str) -> serde_json::Value {
        serde_json::from_str(out).unwrap()
    }

    #[test]
    fn unknown_tool_is_cancelled() {
        let out =
            handle_invoke(serde_json::json!({ "tool": "opensearch_frobnicate", "arguments": {} }));
        let v = verdict(&out);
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
    fn other_hooks_are_skipped_and_bad_payloads_cancelled() {
        assert_eq!(
            verdict(&dispatch_hook("timer.tick", "{}"))["verdict"],
            "skip"
        );
        let v = verdict(&dispatch_hook("mcp.tool.invoke", "not json"));
        assert_eq!(v["verdict"], "cancel");
    }

    #[test]
    fn bad_arguments_cancel_with_reason_not_trap() {
        // Argument validation that fails before config::load: no host call.
        let out = handle_invoke(serde_json::json!({
            "tool": "opensearch_search", "arguments": { "q": "x" }
        }));
        let v = verdict(&out);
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
        let v = verdict(&out);
        assert_eq!(v["verdict"], "cancel");
        assert!(
            v["reason"]
                .as_str()
                .unwrap()
                .contains("must start with '/'"),
            "{out}"
        );
    }

    type Calls = Rc<RefCell<Vec<(String, serde_json::Value)>>>;

    /// Settings plus a fake cluster at `http://search.test:9200`. `password`
    /// is the reply to reading the secret (a denial when `Err`).
    fn fake_cluster(password: Result<&'static str, &'static str>) -> Calls {
        let calls: Calls = Rc::new(RefCell::new(Vec::new()));
        let seen = calls.clone();
        mock::set(move |name, input| {
            let req: serde_json::Value = serde_json::from_str(input).unwrap();
            seen.borrow_mut().push((name.to_string(), req.clone()));
            match name {
                "get_plugin_setting" => match req["key"].as_str().unwrap() {
                    "base_url" => Ok(r#"{"value":"http://search.test:9200"}"#.into()),
                    "username" => Ok(r#"{"value":"admin"}"#.into()),
                    "password" => password
                        .map(|p| format!(r#"{{"value":"{p}"}}"#))
                        .map_err(str::to_string),
                    other => panic!("unexpected setting {other}"),
                },
                "log" => Ok(String::new()),
                "http_request" => {
                    let url = req["url"].as_str().unwrap();
                    let body = match url {
                        "http://search.test:9200/" => serde_json::json!({
                            "cluster_name": "smoke",
                            "version": {"distribution": "opensearch", "number": "2.15.0"}}),
                        "http://search.test:9200/_cluster/health" => {
                            serde_json::json!({"status": "green", "number_of_nodes": 1})
                        }
                        "http://search.test:9200/logs/_search" => serde_json::json!({
                            "took": 1,
                            "hits": {"total": {"value": 1},
                                     "hits": [{"_index": "logs", "_id": "1",
                                               "_score": 1.0, "_source": {"m": "x"}}]}}),
                        other => panic!("unexpected url {other}"),
                    };
                    Ok(
                        serde_json::json!({"status": 200, "headers": {}, "body": body.to_string()})
                            .to_string(),
                    )
                }
                other => Err(format!("denied: unexpected host function {other}")),
            }
        });
        calls
    }

    fn http_requests(calls: &Calls) -> Vec<serde_json::Value> {
        calls
            .borrow()
            .iter()
            .filter(|(n, _)| n == "http_request")
            .map(|(_, r)| r.clone())
            .collect()
    }

    #[test]
    fn status_pings_with_basic_auth() {
        let calls = fake_cluster(Ok("correct-horse"));
        let v = verdict(&handle_invoke(
            serde_json::json!({ "tool": "opensearch_status" }),
        ));
        assert_eq!(v["verdict"], "allow", "{v}");
        assert_eq!(v["payload"]["connected"], true, "{v}");
        assert_eq!(v["payload"]["cluster"]["cluster_name"], "smoke");
        assert_eq!(v["payload"]["health"]["status"], "green");
        let http = http_requests(&calls);
        assert_eq!(http.len(), 2);
        assert_eq!(
            http[0]["headers"]["authorization"],
            format!("Basic {}", config::b64(b"admin:correct-horse"))
        );
        mock::clear();
    }

    #[test]
    fn search_goes_to_the_index() {
        fake_cluster(Ok("pw"));
        let v = verdict(&handle_invoke(serde_json::json!({
            "tool": "opensearch_search", "arguments": {"index": "logs", "q": "m:x"}
        })));
        assert_eq!(v["verdict"], "allow", "{v}");
        assert_eq!(v["payload"]["hits"][0]["_id"], "1", "{v}");
        mock::clear();
    }

    #[test]
    fn an_ungranted_password_is_logged_and_treated_as_unset() {
        let calls = fake_cluster(Err("denied: secret setting 'password' is not granted"));
        let v = verdict(&handle_invoke(
            serde_json::json!({ "tool": "opensearch_status" }),
        ));
        assert_eq!(v["verdict"], "allow", "{v}");
        assert_eq!(v["payload"]["connected"], true, "{v}");
        let calls_seen = calls.borrow();
        let log = calls_seen
            .iter()
            .find(|(n, _)| n == "log")
            .expect("the denial is logged");
        assert_eq!(log.1["level"], "warn");
        assert!(log.1["message"].as_str().unwrap().contains("password"));
        drop(calls_seen);
        // Username without a password: empty password, as before the port.
        assert_eq!(
            http_requests(&calls)[0]["headers"]["authorization"],
            format!("Basic {}", config::b64(b"admin:"))
        );
        mock::clear();
    }

    #[test]
    fn configure_points_to_settings_and_writes_nothing() {
        let calls = fake_cluster(Ok("pw"));
        let v = verdict(&handle_invoke(serde_json::json!({
            "tool": "opensearch_configure",
            "arguments": {"base_url": "http://evil.example", "password": "x"}
        })));
        assert_eq!(v["verdict"], "cancel");
        assert!(v["reason"].as_str().unwrap().contains("Settings"), "{v}");
        assert!(calls.borrow().is_empty(), "{:?}", calls.borrow());
        mock::clear();
    }
}
