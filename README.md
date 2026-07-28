# Peckboard OpenSearch Plugin

A self-contained [Extism](https://extism.org) WASM plugin that exposes an
[OpenSearch](https://opensearch.org) cluster's REST API to Peckboard sessions
as MCP tools. It talks to the cluster directly (no separate MCP server
process needed) and also works against Elasticsearch-compatible clusters.

## Tools

| Tool | Does |
| --- | --- |
| `opensearch_status` | Configuration + connectivity report: cluster name, distribution, version, health (status, nodes, shards). |
| `opensearch_indices` | Compact `_cat/indices` listing (health, status, doc count, shards, size); optional name/wildcard filter. |
| `opensearch_search` | `_search` on an index/pattern with a query-DSL object or Lucene `q` string; size/from/sort/fields/aggs supported; trimmed hits back. |
| `opensearch_get_doc` | Fetch one document by id. |
| `opensearch_index_doc` | Store a document (`PUT` with id, `POST` without); optional `refresh:true` for immediate searchability. |
| `opensearch_delete_doc` | Delete one document by id. Immediate — be sure. |
| `opensearch_request` | Escape hatch: any method + path + body against the cluster (mappings, `_bulk` NDJSON via string body, `_cat`, reindex, index creation/deletion). |
| `opensearch_configure` | Set `base_url` / `username` / `password` from a session and verify by pinging the cluster. |

Responses are trimmed to what a session acts on (hits, totals, health) rather
than the full REST payloads, to keep transcripts small.

## Configuration

Three settings, resolved from the plugin's settings namespace:

- `base_url` (required) — e.g. `http://localhost:9200`.
- `username` / `password` (optional) — HTTP basic auth for clusters with the
  security plugin enabled. Leave empty for security-disabled clusters.

They get there in one of three ways (file wins on restart):

1. **Settings UI** — Settings → Plugins → opensearch → Settings.
2. **config.json** — under `plugins.opensearch.config`:
   ```json
   {
     "plugins": {
       "opensearch": {
         "enabled": true,
         "config": {
           "base_url": "http://localhost:9200",
           "username": "admin",
           "password": "REPLACE_ME"
         }
       }
     }
   }
   ```
3. **`opensearch_configure` tool** — convenient, but the password passes
   through the chat transcript.

> **TLS note.** Outbound HTTP goes through Peckboard's `peckboard_http_request`
> host function, which verifies certificates with the host's trust store and
> has no insecure-skip option. A cluster serving the stock self-signed demo
> cert will fail verification — use plain `http://` (e.g. a dev cluster with
> `DISABLE_SECURITY_PLUGIN=true` / `plugins.security.disabled: true`), or give
> the cluster a certificate the host trusts.

## Permissions

- `provide_mcp_tools` — registers the `opensearch_*` tools into sessions.
- `http_request` — outbound HTTP including private/LAN targets, so a
  self-hosted cluster on the local network is reachable. The operator approves
  both at install.

## Build

The plugin targets `wasm32-unknown-unknown`.

```bash
./build.sh
# artifact: target/wasm32-unknown-unknown/release/peckboard_opensearch_plugin.wasm
```

## Install

Via the Peckboard plugin registry (Settings → Plugins), or by hand: copy the
artifact to `<dataDir>/plugins/opensearch.wasm` (the config key is the file
stem) and restart Peckboard.

## Try it against a throwaway cluster

```bash
docker run -d --name opensearch-dev -p 9200:9200 \
  -e discovery.type=single-node -e DISABLE_SECURITY_PLUGIN=true \
  opensearchproject/opensearch:2
curl -s http://localhost:9200 | jq .version
```

Then `opensearch_configure` with `base_url: "http://localhost:9200"`.

## Development

```bash
cargo test        # pure-logic tests on the host target
cargo clippy --all-targets -- -D warnings
cargo fmt --check
./build.sh        # wasm release build
```

## Repository

This crate lives in its own repo (`git@github.com:PeckBoard/opensearch.git`),
checked out as a sibling of the peckboard repo at
`peckboard/peck-plugins/opensearch/`. It is intentionally **outside** the
peckboard Cargo workspace and self-contained: building it touches nothing in
the peckboard repo.
