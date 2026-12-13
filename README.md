# Peckboard OpenSearch Plugin

A self-contained WebAssembly component plugin (Peckboard plugin SDK) that
exposes an [OpenSearch](https://opensearch.org) cluster's REST API to
Peckboard sessions as MCP tools. It talks to the cluster directly (no separate
MCP server process needed) and also works against Elasticsearch-compatible
clusters.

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
| `opensearch_configure` | Answers where to configure the connection (Settings); it changes nothing. |

Responses are trimmed to what a session acts on (hits, totals, health) rather
than the full REST payloads, to keep transcripts small.

## Configuration

Three settings, edited by the operator in Settings → Plugins → opensearch →
Settings:

- `base_url` (required) — e.g. `http://localhost:9200`.
- `username` / `password` (optional) — HTTP basic auth for clusters with the
  security plugin enabled. Leave empty for security-disabled clusters.

`base_url` names the only origin the plugin may reach and `password` is a
secret, so they are written only through the admin settings API: the plugin
cannot change them, `opensearch_configure` only points to Settings, and
Peckboard's `config.json` no longer seeds them. If the operator does not grant
the `password` secret, the plugin logs it and connects without a password.

> **TLS note.** Outbound HTTP goes through Peckboard's `http-request` host
> function, which verifies certificates with the host's trust store and has
> no insecure-skip option. A cluster serving the stock self-signed demo cert
> will fail verification — use plain `http://` (e.g. a dev cluster with
> `DISABLE_SECURITY_PLUGIN=true` / `plugins.security.disabled: true`), or give
> the cluster a certificate the host trusts.

## Capabilities

- `settings` — read its own settings.
- `secrets` — read the secret `password`.
- `http` — outbound HTTP to **the origin in setting `base_url` only**, with LAN
  and loopback addresses allowed so a self-hosted cluster is reachable (untick
  them at consent for a public cluster). The host checks every request after
  DNS resolution.

## Build

A WebAssembly component for `wasm32-wasip2`, packed with `manifest.json` by
`peck-plugin` (from the Peckboard plugin SDK):

```bash
./build.sh
# artifact: dist/opensearch.wasm
```

## Install

Via the Peckboard plugin registry (Settings → Plugins), or from the Plugins
screen with `dist/opensearch.wasm`. Pushing to `component-port` or a `v*` tag
runs `.github/workflows/release.yml` (the SDK's reusable build workflow).

```bash
docker run -d --name opensearch-dev -p 9200:9200 \
  -e discovery.type=single-node -e DISABLE_SECURITY_PLUGIN=true \
  opensearchproject/opensearch:2
curl -s http://localhost:9200 | jq .version
```

Then `opensearch_configure` with `base_url: "http://localhost:9200"`.
Then set `base_url` to `http://localhost:9200` in Settings → Plugins →
opensearch.
## Development

```bash
cargo test        # pure-logic tests on the host target
cargo test        # pure-logic tests and the tools against a fake cluster (host mock)
cargo clippy --all-targets -- -D warnings
cargo fmt --check
./build.sh        # component build + pack + check

## Repository

This crate lives in its own repo (`git@github.com:PeckBoard/opensearch.git`),
checked out as a sibling of the peckboard repo at
`peckboard/peck-plugins/opensearch/`. It is intentionally **outside** the
peckboard Cargo workspace and self-contained: building it touches nothing in
the peckboard repo.
