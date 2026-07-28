//! The eight MCP tools this plugin provides, on top of [`crate::client`].
//!
//! A curated surface rather than a passthrough: OpenSearch's REST API is huge
//! and stable, so the everyday operations (status, index listing, search,
//! document CRUD) get first-class tools with trimmed, transcript-friendly
//! responses, and everything else — mappings, bulk, aggregation experiments,
//! cat APIs — goes through the `opensearch_request` escape hatch.

use crate::client::{self, expect_2xx};
use crate::config;

/// `opensearch_status` — configuration + connectivity report. Never a hard
/// error: diagnostics belong in the payload.
pub fn status_tool(_args: serde_json::Value) -> Result<serde_json::Value, String> {
    let cfg = match config::load() {
        Ok(c) => c,
        Err(e) => {
            return Ok(serde_json::json!({ "configured": false, "error": e }));
        }
    };
    let mut out = serde_json::json!({
        "configured": true,
        "base_url": cfg.base_url,
        "auth": cfg.username.as_deref().map(|u| format!("basic ({u})")).unwrap_or("none".into()),
    });
    match ping(&cfg) {
        Ok(info) => {
            out["connected"] = true.into();
            out["cluster"] = info;
            match client::request(&cfg, "GET", "/_cluster/health", None)
                .and_then(|r| expect_2xx(r, "reading cluster health"))
            {
                Ok(h) => out["health"] = shape_health(&h),
                Err(e) => out["health_error"] = e.into(),
            }
        }
        Err(e) => {
            out["connected"] = false.into();
            out["error"] = e.into();
        }
    }
    Ok(out)
}

/// `GET /` — the cheapest authenticated call there is; also what `configure`
/// verifies with. Returns a trimmed identity blob.
fn ping(cfg: &config::Config) -> Result<serde_json::Value, String> {
    let root = expect_2xx(
        client::request(cfg, "GET", "/", None)?,
        "connecting to the cluster",
    )?;
    let version = root.get("version").cloned().unwrap_or_default();
    Ok(serde_json::json!({
        "cluster_name": root.get("cluster_name").cloned().unwrap_or_default(),
        "distribution": version.get("distribution").cloned().unwrap_or("elasticsearch-compatible".into()),
        "version": version.get("number").cloned().unwrap_or_default(),
    }))
}

/// Trim `GET /_cluster/health` to what a session acts on.
fn shape_health(h: &serde_json::Value) -> serde_json::Value {
    let pick = |k: &str| h.get(k).cloned().unwrap_or_default();
    serde_json::json!({
        "status": pick("status"),
        "number_of_nodes": pick("number_of_nodes"),
        "active_shards": pick("active_shards"),
        "relocating_shards": pick("relocating_shards"),
        "initializing_shards": pick("initializing_shards"),
        "unassigned_shards": pick("unassigned_shards"),
    })
}

/// `opensearch_indices` — `GET /_cat/indices` as a compact table.
pub fn indices_tool(args: serde_json::Value) -> Result<serde_json::Value, String> {
    let cfg = config::load()?;
    let mut path = "/_cat/indices".to_string();
    if let Some(pattern) = arg_str(&args, "index") {
        path.push('/');
        path.push_str(&config::encode_segment(pattern));
    }
    path.push_str("?format=json");
    let body = expect_2xx(
        client::request(&cfg, "GET", &path, None)?,
        "listing indices",
    )?;
    Ok(shape_indices(&body))
}

/// Map cat-indices rows (`docs.count`, `store.size`, …) to stable keys,
/// sorted by index name.
fn shape_indices(body: &serde_json::Value) -> serde_json::Value {
    let mut rows: Vec<serde_json::Value> = body
        .as_array()
        .map(|a| {
            a.iter()
                .map(|r| {
                    let pick = |k: &str| r.get(k).cloned().unwrap_or_default();
                    serde_json::json!({
                        "index": pick("index"),
                        "health": pick("health"),
                        "status": pick("status"),
                        "docs_count": pick("docs.count"),
                        "primary_shards": pick("pri"),
                        "replicas": pick("rep"),
                        "store_size": pick("store.size"),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    rows.sort_by(|a, b| {
        a["index"]
            .as_str()
            .unwrap_or("")
            .cmp(b["index"].as_str().unwrap_or(""))
    });
    serde_json::json!({ "count": rows.len(), "indices": rows })
}

/// `opensearch_search` — `POST /{index}/_search`, query DSL or Lucene `q`.
pub fn search_tool(args: serde_json::Value) -> Result<serde_json::Value, String> {
    let index = required_str(&args, "index", "an index name or pattern like \"logs-*\"")?;
    let body = build_search_body(&args)?;
    let path = format!("/{}/_search", config::encode_segment(index));
    let doing = format!("searching '{index}'");
    let result = expect_2xx(
        client::request(&cfg()?, "POST", &path, Some(&body))?,
        &doing,
    )?;
    Ok(shape_search(&result))
}

/// Assemble the `_search` request body from tool arguments. Pure, so the
/// query/q exclusivity and defaults are testable.
fn build_search_body(args: &serde_json::Value) -> Result<serde_json::Value, String> {
    let query = args.get("query").filter(|v| !v.is_null());
    let q = arg_str(args, "q");
    if query.is_some() && q.is_some() {
        return Err(
            "pass either 'query' (query DSL object) or 'q' (Lucene string), not both".into(),
        );
    }
    if let Some(query) = query
        && !query.is_object()
    {
        return Err(
            "'query' must be a query-DSL object, e.g. {\"match\": {\"field\": \"value\"}}".into(),
        );
    }
    let mut body = serde_json::json!({
        "size": args.get("size").and_then(|v| v.as_u64()).unwrap_or(10),
    });
    if let Some(query) = query {
        body["query"] = query.clone();
    } else if let Some(q) = q {
        body["query"] = serde_json::json!({ "query_string": { "query": q } });
    }
    if let Some(from) = args.get("from").and_then(|v| v.as_u64()) {
        body["from"] = from.into();
    }
    match args.get("sort") {
        None | Some(serde_json::Value::Null) => {}
        Some(serde_json::Value::String(s)) => body["sort"] = serde_json::json!([sort_entry(s)]),
        Some(serde_json::Value::Array(a)) => {
            let entries: Vec<serde_json::Value> = a
                .iter()
                .map(|e| match e {
                    serde_json::Value::String(s) => sort_entry(s),
                    other => other.clone(),
                })
                .collect();
            body["sort"] = entries.into();
        }
        Some(_) => {
            return Err("'sort' must be a string like \"timestamp:desc\" or an array".into());
        }
    }
    if let Some(fields) = args.get("fields").and_then(|v| v.as_array()) {
        body["_source"] = fields.clone().into();
    }
    if let Some(aggs) = args.get("aggs").filter(|v| v.is_object()) {
        body["aggs"] = aggs.clone();
    }
    Ok(body)
}
/// One body `sort` entry from a string. The `field:asc|desc` shorthand only
/// exists in the URL `sort=` parameter — in a request body a bare string is a
/// field NAME, so translate the shorthand to the object form (verified
/// against OpenSearch 2.19: `["ts:desc"]` fails with "No mapping found for
/// [ts:desc]"). Plain field names pass through untouched.
fn sort_entry(s: &str) -> serde_json::Value {
    if let Some((field, dir)) = s.rsplit_once(':')
        && matches!(dir, "asc" | "desc")
    {
        return serde_json::json!({ field: { "order": dir } });
    }
    serde_json::Value::String(s.to_string())
}

/// Trim a `_search` response: drop `_shards`/score noise, keep hits (with
/// `highlight` when present) and aggregations.
fn shape_search(result: &serde_json::Value) -> serde_json::Value {
    let hits_obj = result.get("hits").cloned().unwrap_or_default();
    let hits: Vec<serde_json::Value> = hits_obj
        .get("hits")
        .and_then(|h| h.as_array())
        .map(|a| {
            a.iter()
                .map(|h| {
                    let mut e = serde_json::json!({
                        "_index": h.get("_index").cloned().unwrap_or_default(),
                        "_id": h.get("_id").cloned().unwrap_or_default(),
                        "_score": h.get("_score").cloned().unwrap_or_default(),
                        "_source": h.get("_source").cloned().unwrap_or_default(),
                    });
                    if let Some(hl) = h.get("highlight") {
                        e["highlight"] = hl.clone();
                    }
                    e
                })
                .collect()
        })
        .unwrap_or_default();
    let mut out = serde_json::json!({
        "took_ms": result.get("took").cloned().unwrap_or_default(),
        "timed_out": result.get("timed_out").cloned().unwrap_or_default(),
        "total": hits_obj.get("total").cloned().unwrap_or_default(),
        "hits": hits,
    });
    if let Some(aggs) = result.get("aggregations") {
        out["aggregations"] = aggs.clone();
    }
    out
}

/// `opensearch_get_doc` — `GET /{index}/_doc/{id}`.
pub fn get_doc_tool(args: serde_json::Value) -> Result<serde_json::Value, String> {
    let index = required_str(&args, "index", "the index holding the document")?;
    let id = required_str(&args, "id", "the document id")?;
    let reply = client::request(&cfg()?, "GET", &doc_path(index, Some(id)), None)?;
    if reply.status == 404 {
        return Err(format!("document '{id}' not found in index '{index}'"));
    }
    let doc = expect_2xx(reply, &format!("fetching document '{id}' from '{index}'"))?;
    Ok(serde_json::json!({
        "_index": doc.get("_index").cloned().unwrap_or_default(),
        "_id": doc.get("_id").cloned().unwrap_or_default(),
        "_version": doc.get("_version").cloned().unwrap_or_default(),
        "_source": doc.get("_source").cloned().unwrap_or_default(),
    }))
}

/// `opensearch_index_doc` — `PUT/POST /{index}/_doc[/{id}]`, creating the
/// index on first write (OpenSearch auto-creates by default).
pub fn index_doc_tool(args: serde_json::Value) -> Result<serde_json::Value, String> {
    let index = required_str(&args, "index", "the index to write to")?;
    let document = args
        .get("document")
        .filter(|v| v.is_object())
        .ok_or("'document' is required — the JSON object to store")?;
    let id = arg_str(&args, "id");
    let mut path = doc_path(index, id);
    if wants_refresh(&args) {
        path.push_str("?refresh=true");
    }
    let method = if id.is_some() { "PUT" } else { "POST" };
    let doing = format!("indexing into '{index}'");
    let result = expect_2xx(
        client::request(&cfg()?, method, &path, Some(document))?,
        &doing,
    )?;
    Ok(shape_write_result(&result))
}

/// `opensearch_delete_doc` — `DELETE /{index}/_doc/{id}`.
pub fn delete_doc_tool(args: serde_json::Value) -> Result<serde_json::Value, String> {
    let index = required_str(&args, "index", "the index holding the document")?;
    let id = required_str(&args, "id", "the document id to delete")?;
    let mut path = doc_path(index, Some(id));
    if wants_refresh(&args) {
        path.push_str("?refresh=true");
    }
    let reply = client::request(&cfg()?, "DELETE", &path, None)?;
    if reply.status == 404 {
        return Err(format!(
            "document '{id}' not found in index '{index}' — nothing deleted"
        ));
    }
    let result = expect_2xx(reply, &format!("deleting '{id}' from '{index}'"))?;
    Ok(shape_write_result(&result))
}

/// `opensearch_request` — the escape hatch: any REST call against the
/// cluster. The description carries the destructive-use warning; here we only
/// keep the path inside the cluster.
pub fn request_tool(args: serde_json::Value) -> Result<serde_json::Value, String> {
    let method = args
        .get("method")
        .and_then(|v| v.as_str())
        .map(str::to_ascii_uppercase)
        .unwrap_or("GET".into());
    if !matches!(
        method.as_str(),
        "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE"
    ) {
        return Err(format!("method '{method}' is not permitted"));
    }
    let path = required_str(
        &args,
        "path",
        "an absolute API path like \"/logs/_mapping\"",
    )?;
    validate_raw_path(path)?;
    let body = args.get("body").filter(|v| !v.is_null());
    let reply = client::request(&cfg()?, &method, path, body)?;
    let doing = format!("calling {method} {path}");
    let status = reply.status;
    let body = expect_2xx(reply, &doing)?;
    Ok(serde_json::json!({ "status": status, "body": body }))
}

/// The escape hatch still only talks to the configured cluster: absolute
/// in-cluster paths, no scheme smuggling.
fn validate_raw_path(path: &str) -> Result<(), String> {
    if !path.starts_with('/') {
        return Err("'path' must start with '/' (an absolute cluster API path)".into());
    }
    if path.contains("://") {
        return Err("'path' is a cluster API path, not a full URL".into());
    }
    Ok(())
}

/// `opensearch_configure` — store connection settings, then (by default)
/// verify by pinging the cluster.
pub fn configure_tool(args: serde_json::Value) -> Result<serde_json::Value, String> {
    let base_url = arg_str(&args, "base_url");
    // Unlike base_url, empty strings here are meaningful: they clear the
    // credential (switching to an unauthenticated cluster).
    let username = args.get("username").and_then(|v| v.as_str()).map(str::trim);
    let password = args.get("password").and_then(|v| v.as_str()).map(str::trim);
    let verify = args.get("verify").and_then(|v| v.as_bool()).unwrap_or(true);
    if base_url.is_none() && username.is_none() && password.is_none() {
        return Err(
            "nothing to configure — pass base_url (and username/password for a secured cluster), \
             or use opensearch_status to inspect the current state"
                .to_string(),
        );
    }
    if let Some(url) = base_url {
        if !url.starts_with("http://") && !url.starts_with("https://") {
            return Err("base_url must start with http:// or https://".to_string());
        }
        config::set_setting("base_url", url)?;
    }
    if let Some(user) = username {
        config::set_setting("username", user)?;
    }
    if let Some(pass) = password {
        config::set_setting("password", pass)?;
    }

    let mut out = serde_json::json!({ "saved": true });
    if let Some(url) = base_url {
        out["base_url"] = url.into();
    }
    if let Some(user) = username {
        out["username"] = user.into();
    }
    if let Some(pass) = password {
        out["password"] = config::mask_secret(pass).into();
    }
    if verify {
        match config::load().and_then(|cfg| ping(&cfg)) {
            Ok(info) => {
                out["verified"] = true.into();
                out["cluster"] = info;
            }
            Err(e) => {
                out["verified"] = false.into();
                out["verify_error"] = e.into();
            }
        }
    }
    Ok(out)
}

// ── Small shared helpers ──────────────────────────────────────────────

fn cfg() -> Result<config::Config, String> {
    config::load()
}

/// `/{index}/_doc[/{id}]` with both segments percent-encoded.
fn doc_path(index: &str, id: Option<&str>) -> String {
    let mut p = format!("/{}/_doc", config::encode_segment(index));
    if let Some(id) = id {
        p.push('/');
        p.push_str(&config::encode_segment(id));
    }
    p
}

/// Trim an index/delete acknowledgement to its actionable core.
fn shape_write_result(result: &serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "_index": result.get("_index").cloned().unwrap_or_default(),
        "_id": result.get("_id").cloned().unwrap_or_default(),
        "result": result.get("result").cloned().unwrap_or_default(),
        "_version": result.get("_version").cloned().unwrap_or_default(),
    })
}

fn wants_refresh(args: &serde_json::Value) -> bool {
    args.get("refresh")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

fn arg_str<'a>(args: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn required_str<'a>(args: &'a serde_json::Value, key: &str, what: &str) -> Result<&'a str, String> {
    arg_str(args, key).ok_or_else(|| format!("'{key}' is required — {what}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_body_defaults_and_lucene_q() {
        let b = build_search_body(&serde_json::json!({ "q": "level:ERROR" })).unwrap();
        assert_eq!(b["size"], 10);
        assert_eq!(b["query"]["query_string"]["query"], "level:ERROR");
        assert!(b.get("from").is_none());
    }

    #[test]
    fn search_body_takes_dsl_size_from_sort_fields() {
        let b = build_search_body(&serde_json::json!({
            "query": { "match": { "msg": "boot" } },
            "size": 3, "from": 6, "sort": "ts:desc", "fields": ["msg", "ts"]
        }))
        .unwrap();
        assert_eq!(b["query"]["match"]["msg"], "boot");
        assert_eq!(b["size"], 3);
        assert_eq!(b["from"], 6);
        assert_eq!(
            b["sort"],
            serde_json::json!([{ "ts": { "order": "desc" } }])
        );
        assert_eq!(b["_source"], serde_json::json!(["msg", "ts"]));
    }

    #[test]
    fn sort_strings_translate_to_body_form() {
        // Shorthand → object form; bare field names and object entries as-is.
        let b = build_search_body(&serde_json::json!({
            "sort": ["ts:desc", "level", { "cpu": { "order": "asc" } }]
        }))
        .unwrap();
        assert_eq!(
            b["sort"],
            serde_json::json!([
                { "ts": { "order": "desc" } },
                "level",
                { "cpu": { "order": "asc" } }
            ])
        );
        // A colon that isn't an order suffix stays a field name.
        assert_eq!(sort_entry("host:port"), serde_json::json!("host:port"));
    }

    #[test]
    fn search_body_rejects_query_plus_q_and_bad_shapes() {
        assert!(build_search_body(&serde_json::json!({ "query": {}, "q": "x" })).is_err());
        assert!(build_search_body(&serde_json::json!({ "query": "not-an-object" })).is_err());
        assert!(build_search_body(&serde_json::json!({ "sort": 42 })).is_err());
    }

    #[test]
    fn search_shaping_keeps_hits_total_and_aggs() {
        let shaped = shape_search(&serde_json::json!({
            "took": 4, "timed_out": false,
            "_shards": { "total": 5 },
            "hits": {
                "total": { "value": 2, "relation": "eq" },
                "hits": [
                    { "_index": "logs", "_id": "1", "_score": 1.2,
                      "_source": { "msg": "a" }, "_ignored": ["x"] },
                    { "_index": "logs", "_id": "2", "_score": 0.4,
                      "_source": { "msg": "b" }, "highlight": { "msg": ["<em>b</em>"] } }
                ]
            },
            "aggregations": { "levels": { "buckets": [] } }
        }));
        assert_eq!(shaped["took_ms"], 4);
        assert_eq!(shaped["total"]["value"], 2);
        assert_eq!(shaped["hits"][0]["_id"], "1");
        assert!(shaped["hits"][0].get("_ignored").is_none());
        assert_eq!(shaped["hits"][1]["highlight"]["msg"][0], "<em>b</em>");
        assert_eq!(
            shaped["aggregations"]["levels"]["buckets"],
            serde_json::json!([])
        );
        assert!(shaped.get("_shards").is_none());
    }

    #[test]
    fn indices_shaping_renames_and_sorts() {
        let shaped = shape_indices(&serde_json::json!([
            { "index": "zeta", "health": "green", "status": "open",
              "docs.count": "9", "pri": "1", "rep": "0", "store.size": "10kb" },
            { "index": "alpha", "health": "yellow", "status": "open",
              "docs.count": "2", "pri": "1", "rep": "1", "store.size": "4kb" }
        ]));
        assert_eq!(shaped["count"], 2);
        assert_eq!(shaped["indices"][0]["index"], "alpha");
        assert_eq!(shaped["indices"][0]["docs_count"], "2");
        assert_eq!(shaped["indices"][1]["store_size"], "10kb");
    }

    #[test]
    fn doc_paths_are_encoded() {
        assert_eq!(doc_path("logs", Some("a/b 1")), "/logs/_doc/a%2Fb%201");
        assert_eq!(doc_path("logs", None), "/logs/_doc");
    }

    #[test]
    fn raw_path_validation() {
        assert!(validate_raw_path("/_cat/shards?v").is_ok());
        assert!(validate_raw_path("logs/_search").is_err());
        assert!(validate_raw_path("/x/https://evil").is_err());
    }

    #[test]
    fn write_result_shaping_trims() {
        let shaped = shape_write_result(&serde_json::json!({
            "_index": "logs", "_id": "7", "result": "created", "_version": 1,
            "_shards": { "total": 2 }, "_seq_no": 0, "_primary_term": 1
        }));
        assert_eq!(
            shaped,
            serde_json::json!({
                "_index": "logs", "_id": "7", "result": "created", "_version": 1
            })
        );
    }
}
