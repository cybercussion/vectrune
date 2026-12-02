# Vectrune Remote Public MCP Worker

Minimal, zero-database Cloudflare Worker serving a read-only Model Context Protocol (MCP) endpoint over Streamable HTTP (`POST` JSON-RPC 2.0) backed by `https://vectrune.com/docs-index.json`.

## Endpoints

- `GET /` or `GET /mcp`: Service metadata and tool list.
- `POST /` or `POST /mcp`: MCP JSON-RPC 2.0 (`initialize`, `notifications/initialized`, `ping`, `tools/list`, `tools/call`).

## Tools

- `search_vectrune_docs(query, runtime?, chapter?, limit?)`
- `get_vectrune_entry(name)`
- `list_vectrune_guides()`
- `get_vectrune_guide(route)`

## Deploying to `mcp.vectrune.com`

1. Keep `vectrune.com` registered in AWS Route 53 and delegate its nameservers to Cloudflare Free DNS (preserving your existing GitHub Pages records for `vectrune.com`).
2. Uncomment the `[[routes]]` block in `wrangler.toml` for `mcp.vectrune.com`.
3. Deploy with Wrangler:

```sh
cd tools/mcp-worker
npx wrangler deploy
```

4. Optionally add a Cloudflare Free WAF Rate Limiting rule on `mcp.vectrune.com` (e.g., 60 requests/minute per IP) so abusive traffic is blocked before invoking the Worker.

## Quick Verification

```sh
curl -sS -X POST https://mcp.vectrune.com/mcp \
  -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/list"}'
```
