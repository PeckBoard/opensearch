//! The plugin manifest: identity, the single `mcp.tool.invoke` hook, the MCP
//! tools this plugin provides (with their input schemas), the operator
//! settings (`base_url`, `username`, `password`) Peckboard's Settings UI
//! renders, and the host permissions those tools require
//! (`provide_mcp_tools` + `http_request` for the outbound calls to the
//! OpenSearch cluster, which may live on the LAN).

/// Build the manifest JSON string returned by the `manifest` export.
pub fn manifest_json() -> String {
    let manifest = serde_json::json!({
        "description": env!("CARGO_PKG_DESCRIPTION"),
        "version": env!("CARGO_PKG_VERSION"),
        "repository": env!("CARGO_PKG_REPOSITORY"),

        "hooks": ["mcp.tool.invoke"],

        // A slow aggregation over a big index can take a while; the default
        // 2 s Extism call budget counts host-side HTTP time, so raise it to
        // cover the client's 60 s per-exchange timeout.
        "call_timeout_secs": 90,

        // Operator-editable connection settings, rendered by Peckboard's
        // Settings UI (Plugins → opensearch → Settings). They live in the
        // same plugin-settings rows `config::load` reads, so a value saved in
        // the form is exactly what the next tool call uses — and unlike
        // opensearch_configure, the password never passes through a chat
        // transcript. Keys deliberately match the config.json seeding block.
        "settings": [
            {
                "key": "base_url",
                "title": "OpenSearch URL",
                "description": "Root URL of the OpenSearch cluster, e.g. \"http://localhost:9200\". HTTPS needs a certificate the host trusts (self-signed demo certs will fail verification).",
                "required": true,
                "type": "url",
                "placeholder": "http://localhost:9200"
            },
            {
                "key": "username",
                "title": "Username",
                "description": "Basic-auth username for a security-enabled cluster (e.g. \"admin\"). Leave empty when security is disabled.",
                "required": false,
                "type": "string",
                "placeholder": "admin"
            },
            {
                "key": "password",
                "title": "Password",
                "description": "Basic-auth password paired with the username. Leave empty when security is disabled.",
                "required": false,
                "type": "string",
                "secret": true,
                "placeholder": ""
            }
        ],
        "mcp_tools": [
            {
                "name": "opensearch_status",
                "title": "OpenSearch connection status",
                "description": "Check the OpenSearch connection: whether base_url (and credentials) are configured, and if so ping the cluster and report its name, distribution, version, and cluster health (status, nodes, shard counts). Start here when OpenSearch tools misbehave.",
                "input_schema": {
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }
            },
            {
                "name": "opensearch_indices",
                "title": "List OpenSearch indices",
                "description": "List the cluster's indices with health, open/close status, document count, shard layout, and on-disk size (GET /_cat/indices). Pass index to filter by name or wildcard pattern, e.g. \"logs-*\".",
                "input_schema": {
                    "type": "object",
                    "properties": {
                        "index": {
                            "type": "string",
                            "description": "Only indices matching this name or wildcard pattern, e.g. \"logs-*\". Omit for all."
                        }
                    },
                    "additionalProperties": false
                }
            },
            {
                "name": "opensearch_search",
                "title": "Search an OpenSearch index",
                "description": "Run a search against an index (or comma list / wildcard pattern). Pass query as a full query-DSL object for structured queries and aggregations, or q as a Lucene query string (e.g. \"level:ERROR AND service:api\") for quick lookups. Returns trimmed hits (_index, _id, _score, _source) plus total and any aggregation results.",
                "input_schema": {
                    "type": "object",
                    "properties": {
                        "index": {
                            "type": "string",
                            "description": "Index name, comma list, or wildcard pattern, e.g. \"logs-*\"."
                        },
                        "query": {
                            "type": "object",
                            "description": "Query-DSL object, e.g. {\"match\": {\"message\": \"timeout\"}}. Omit (and omit q) to match all."
                        },
                        "q": {
                            "type": "string",
                            "description": "Lucene query string alternative to query, e.g. \"level:ERROR\"."
                        },
                        "size": {
                            "type": "integer",
                            "description": "Max hits to return (default 10)."
                        },
                        "from": {
                            "type": "integer",
                            "description": "Offset for pagination (default 0)."
                        },
                        "sort": {
                            "description": "Sort spec: \"field:desc\" or an array of such strings / query-DSL sort objects.",
                            "anyOf": [
                                { "type": "string" },
                                { "type": "array" }
                            ]
                        },
                        "fields": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "Restrict _source to these fields, e.g. [\"message\", \"timestamp\"]."
                        },
                        "aggs": {
                            "type": "object",
                            "description": "Aggregations object, e.g. {\"levels\": {\"terms\": {\"field\": \"level\"}}}."
                        }
                    },
                    "required": ["index"],
                    "additionalProperties": false
                }
            },
            {
                "name": "opensearch_get_doc",
                "title": "Get an OpenSearch document",
                "description": "Fetch one document by id (GET /{index}/_doc/{id}); returns its _source and version, or an error if it does not exist.",
                "input_schema": {
                    "type": "object",
                    "properties": {
                        "index": { "type": "string", "description": "The index holding the document." },
                        "id": { "type": "string", "description": "The document id." }
                    },
                    "required": ["index", "id"],
                    "additionalProperties": false
                }
            },
            {
                "name": "opensearch_index_doc",
                "title": "Index an OpenSearch document",
                "description": "Store a JSON document. With id it overwrites that document (PUT); without, OpenSearch assigns an id (POST). The index is auto-created on first write with default settings. Set refresh:true to make the write immediately searchable (slower; leave off for bulk-ish loops).",
                "input_schema": {
                    "type": "object",
                    "properties": {
                        "index": { "type": "string", "description": "The index to write to." },
                        "document": { "type": "object", "description": "The JSON document body to store." },
                        "id": { "type": "string", "description": "Document id; omit to let OpenSearch assign one." },
                        "refresh": { "type": "boolean", "description": "Make the write visible to search immediately (default false)." }
                    },
                    "required": ["index", "document"],
                    "additionalProperties": false
                }
            },
            {
                "name": "opensearch_delete_doc",
                "title": "Delete an OpenSearch document",
                "description": "Delete one document by id (DELETE /{index}/_doc/{id}). Takes effect immediately; be sure before deleting. Errors if the document does not exist.",
                "input_schema": {
                    "type": "object",
                    "properties": {
                        "index": { "type": "string", "description": "The index holding the document." },
                        "id": { "type": "string", "description": "The document id to delete." },
                        "refresh": { "type": "boolean", "description": "Make the deletion visible to search immediately (default false)." }
                    },
                    "required": ["index", "id"],
                    "additionalProperties": false
                }
            },
            {
                "name": "opensearch_request",
                "title": "Raw OpenSearch REST request",
                "description": "Escape hatch: call any OpenSearch REST endpoint on the configured cluster — mappings (GET /{index}/_mapping), index creation with explicit settings (PUT /{index}), _bulk, _cat APIs, reindex, cluster settings. body may be a JSON object, or a string sent verbatim (NDJSON for _bulk — end it with a newline). Destructive endpoints (DELETE /{index}, _delete_by_query) take effect immediately; be sure before calling them.",
                "input_schema": {
                    "type": "object",
                    "properties": {
                        "method": {
                            "type": "string",
                            "enum": ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE"],
                            "description": "HTTP method (default GET)."
                        },
                        "path": {
                            "type": "string",
                            "description": "Absolute API path incl. query string, e.g. \"/logs/_mapping\" or \"/_cat/shards?v&format=json\"."
                        },
                        "body": {
                            "description": "Request body: JSON object, or string sent verbatim (e.g. NDJSON for /_bulk).",
                            "anyOf": [
                                { "type": "object" },
                                { "type": "array" },
                                { "type": "string" }
                            ]
                        }
                    },
                    "required": ["path"],
                    "additionalProperties": false
                }
            },
            {
                "name": "opensearch_configure",
                "title": "Configure the OpenSearch connection",
                "description": "Set which OpenSearch cluster this Peckboard talks to: base_url (e.g. \"http://localhost:9200\"), plus username/password for a security-enabled cluster (empty strings clear them). Verifies the connection by default and reports the cluster info. Note the password passes through the chat transcript; operators who prefer not to can instead set these in Settings → Plugins → opensearch, or in Peckboard's config.json under plugins.opensearch.config.",
                "input_schema": {
                    "type": "object",
                    "properties": {
                        "base_url": {
                            "type": "string",
                            "description": "Root URL of the cluster, e.g. \"http://localhost:9200\" (https needs a host-trusted certificate)."
                        },
                        "username": {
                            "type": "string",
                            "description": "Basic-auth username; empty string clears it (unauthenticated cluster)."
                        },
                        "password": {
                            "type": "string",
                            "description": "Basic-auth password; empty string clears it."
                        },
                        "verify": {
                            "type": "boolean",
                            "description": "Ping the cluster after saving (default true)."
                        }
                    },
                    "additionalProperties": false
                }
            }
        ],

        "permissions": [
            "provide_mcp_tools",
            "http_request"
        ],
    });
    manifest.to_string()
}

#[cfg(test)]
mod tests {
    #[test]
    fn manifest_is_valid_json_with_required_fields() {
        let m: serde_json::Value = serde_json::from_str(&super::manifest_json()).unwrap();
        assert!(!m["description"].as_str().unwrap().is_empty());
        assert!(!m["version"].as_str().unwrap().is_empty());
        assert_eq!(m["hooks"], serde_json::json!(["mcp.tool.invoke"]));
        assert_eq!(m["mcp_tools"].as_array().unwrap().len(), 8);
        // Settings the operator edits in Peckboard's UI: URL + optional
        // basic-auth pair, keyed exactly as config.rs reads them.
        let settings = m["settings"].as_array().unwrap();
        assert_eq!(settings.len(), 3);
        assert_eq!(settings[0]["key"], "base_url");
        assert_eq!(settings[0]["type"], "url");
        assert_eq!(settings[0]["required"], true);
        assert_eq!(settings[1]["key"], "username");
        assert_eq!(settings[1]["required"], false);
        assert_eq!(settings[2]["key"], "password");
        assert_eq!(settings[2]["secret"], true);
        let perms = m["permissions"].as_array().unwrap();
        assert!(perms.contains(&serde_json::json!("provide_mcp_tools")));
        assert!(perms.contains(&serde_json::json!("http_request")));
        // Tool-name rule enforced by core: [a-z0-9_], ≤64 chars.
        for t in m["mcp_tools"].as_array().unwrap() {
            let name = t["name"].as_str().unwrap();
            assert!(
                name.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
                    && name.len() <= 64,
                "bad tool name {name}"
            );
        }
    }

    #[test]
    fn every_tool_has_schema_and_description() {
        let m: serde_json::Value = serde_json::from_str(&super::manifest_json()).unwrap();
        for t in m["mcp_tools"].as_array().unwrap() {
            assert!(!t["description"].as_str().unwrap().is_empty(), "{t}");
            assert_eq!(t["input_schema"]["type"], "object", "{t}");
            assert_eq!(t["input_schema"]["additionalProperties"], false, "{t}");
        }
    }
}
