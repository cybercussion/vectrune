# MCP Servers (`@App type = MCP`)

Vectrune supports building Model Context Protocol (MCP) servers directly in Rune files using `@App type = MCP`. A single `.rune` document can expose **Tools**, **Resources** (static and URI templates), and **Prompts**, backed by `@Memory`, `@DataSource`, `@Schema`, `@Values`, `@Authentication`, and `@BackgroundJob`.

## Quick Example

See [examples/api/notes_mcp.rune](../../examples/api/notes_mcp.rune):

```rune
#!RUNE

@App
name = notes-mcp
version = 1.0.0
type = MCP
instructions = "Use these tools and resources to list, search, and create notes."

@Schema/NewNote
title = string
body = string
tag = string?

@MCP/Tool/add_note
description = "Create and store a new note"
input = NewNote
run:
    notes = memory.get "notes"
    next_id = notes.max it.id + 1
    note = { id: next_id, title: title, body: body, tag: tag }
    memory.append "notes" note
    return note

@MCP/Resource/note_item
uri = "notes://item/{id}"
name = "Note by ID"
mime_type = "application/json"
run:
    notes = memory.get "notes"
    note = notes.find it.id == id
    if note == null:
        respond 404 "Note not found"
    return note

@MCP/Prompt/summarize_notes
description = "Generate a prompt to summarize notes on a topic"
params:
    topic: string "Topic to focus the summary on"
    style?: string "Optional style"
run:
    notes = memory.get "notes"
    respond 200 "Summarize the notes related to {topic} using style '{style}':\n{notes}"
```

## Transports

`@App type = MCP` supports both standard MCP transports:

- **stdio (default)**: newline-delimited JSON-RPC 2.0 on `stdin`/`stdout` (all runtime logs are automatically routed to `stderr`). Ideal for local MCP clients such as Claude Desktop, Cursor, and Antigravity:
  ```sh
  vectrune examples/api/notes_mcp.rune
  ```
- **Streamable HTTP**: JSON-RPC 2.0 over `POST <endpoint>` (default `/mcp`), plus `GET <endpoint>` discovery metadata and `DELETE <endpoint>` session close. Activated by setting `transport = http` or `port` / `host` / `endpoint` in `@App`, or by passing `--transport http` or `--port`:
  ```sh
  vectrune examples/api/notes_mcp.rune --transport http --port 3000
  ```

Supported MCP protocol versions: `2024-11-05`, `2025-03-26`, and `2025-06-18`.

## Declarations

### `@App` fields for MCP

- `type = MCP` (case-insensitive)
- `name` — MCP `serverInfo.name`
- `version` — MCP `serverInfo.version` (default `1.0.0`)
- `instructions` — optional `initialize` server instructions string
- `transport` — `"stdio"` or `"http"` (defaults to `http` if `port`, `host`, or `endpoint` is set; otherwise `stdio`)
- `endpoint` — HTTP Streamable MCP path (default `/mcp`)
- `host`, `port`, `default_auth`, `cors`, `rate_limit` — HTTP server settings shared with REST and GraphQL

### `@MCP/Tool/<name>`

Exposes an MCP tool via `tools/list` and `tools/call`.

- `description` — tool description shown to the model
- `title` — optional human-readable display title
- `params:` — inline parameter declarations (`name: type "description"`, `name?: type "description"`, `(required)`, `(optional)`)
- `input = SchemaName` — build `inputSchema` from `@Schema/<SchemaName>` (fields ending with `?` are optional)
- `input_schema = {...}` — explicit raw JSON Schema object
- `read_only`, `destructive`, `idempotent`, `open_world` — boolean MCP tool annotations
- `roles`, `scopes` — per-tool RBAC checks when HTTP authentication is configured
- `run:` — step block; tool arguments are bound directly as typed variables and as `args.<name>`. Returning an object includes `structuredContent` alongside text content; `respond 4xx/5xx` or step failures return `isError: true`.

### `@MCP/Resource/<name>`

Exposes a static resource (`resources/list`) or a URI template (`resources/templates/list`, when `uri` contains `{param}` placeholders) readable via `resources/read`.

- `uri` — required resource URI or URI template (e.g. `notes://all` or `notes://item/{id}`)
- `name` — display name (defaults to section name)
- `description` — optional description
- `mime_type` — MIME type (default `text/plain`)
- `roles`, `scopes` — optional HTTP RBAC checks
- `run:` — step block; `uri` and any captured `{param}` template segments are bound in context.

### `@MCP/Prompt/<name>`

Exposes a reusable prompt template via `prompts/list` and `prompts/get`.

- `description` — optional prompt description
- `params:` — prompt arguments (`name: string "desc"`, `name?: string "desc"`)
- `roles`, `scopes` — optional HTTP RBAC checks
- `run:` — step block returning either a text string (wrapped as a single `user` message), an array of `{ role, content }` message objects, or a full `{ messages: [...] }` object.

## HTTP Authentication & Validation

In HTTP mode, `@App type = MCP` reuses `@Authentication/*` schemes, `default_auth`, `cors`, `rate_limit`, and JWT `token_endpoint` middleware from REST/GraphQL. Authenticated caller info is exposed in `auth` (`auth.sub`, `auth.roles`, `auth.scopes`), and per-tool/resource/prompt `roles` and `scopes` return JSON-RPC `-32003` Forbidden errors when unsatisfied.

Validate MCP apps statically with:

```sh
vectrune check examples/api/notes_mcp.rune
```
