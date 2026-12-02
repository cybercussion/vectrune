/**
 * Read-only public MCP server for Vectrune documentation over Streamable HTTP.
 * Designed for Cloudflare Workers (e.g. https://mcp.vectrune.com or https://vectrune.com/mcp).
 * Zero external dependencies and zero database: reads & caches https://vectrune.com/docs-index.json.
 */

const DEFAULT_DOCS_INDEX_URL = 'https://vectrune.com/docs-index.json';
const DEFAULT_PROTOCOL_VERSION = '2025-03-26';
const DEFAULT_CACHE_TTL_MS = 5 * 60 * 1000;
const SERVER_NAME = 'vectrune-mcp-remote';
const SERVER_VERSION = '1.0.0';

let memoryCache = {
  url: null,
  etag: null,
  fetchedAt: 0,
  index: null,
};

const CORS_HEADERS = {
  'Access-Control-Allow-Origin': '*',
  'Access-Control-Allow-Methods': 'GET, POST, OPTIONS',
  'Access-Control-Allow-Headers': 'Content-Type, Accept, Mcp-Session-Id, MCP-Protocol-Version',
  'Access-Control-Max-Age': '86400',
};

export const TOOL_DEFINITIONS = [
  {
    name: 'search_vectrune_docs',
    description:
      'Search the Vectrune reference manual (functions, declarations, fields, aliases, Rune-Web commands, and CLI options). Filter optionally by runtime or chapter.',
    inputSchema: {
      type: 'object',
      properties: {
        query: {
          type: 'string',
          description: 'Search query (function name, declaration, field, alias, or keywords).',
        },
        runtime: {
          type: 'string',
          description: "Optional runtime filter substring (e.g. 'Native', 'Rune-Web', 'CLI', 'Pixel').",
        },
        chapter: {
          type: 'string',
          description: "Optional chapter ID or title (e.g. 'native', 'web', 'declarations', 'cli', 'language').",
        },
        limit: {
          type: 'integer',
          description: 'Maximum number of results to return (default 10, max 50).',
          minimum: 1,
          maximum: 50,
        },
      },
      required: ['query'],
    },
    annotations: {
      readOnlyHint: true,
      idempotentHint: true,
      openWorldHint: false,
    },
  },
  {
    name: 'get_vectrune_entry',
    description:
      "Fetch the full reference entry for a Vectrune symbol, alias, ID, or declaration field (e.g. 'memory.set', '@BackgroundJob', '@BackgroundJob.mode', 'increment', '++').",
    inputSchema: {
      type: 'object',
      properties: {
        name: {
          type: 'string',
          description: "Exact entry name, alias, ID, or '<Entry>.<field>' name.",
        },
      },
      required: ['name'],
    },
    annotations: {
      readOnlyHint: true,
      idempotentHint: true,
      openWorldHint: false,
    },
  },
  {
    name: 'list_vectrune_guides',
    description:
      'List all Vectrune conceptual and walkthrough guides with their route, summary, section titles, and canonical URL.',
    inputSchema: {
      type: 'object',
      properties: {},
    },
    annotations: {
      readOnlyHint: true,
      idempotentHint: true,
      openWorldHint: false,
    },
  },
  {
    name: 'get_vectrune_guide',
    description:
      'Fetch the full content of a Vectrune guide (including runnable Rune examples and CLI commands) by route or label.',
    inputSchema: {
      type: 'object',
      properties: {
        route: {
          type: 'string',
          description: "Guide route or label (e.g. 'docs/getting-started', 'rest', 'Quickstart', 'storage').",
        },
      },
      required: ['route'],
    },
    annotations: {
      readOnlyHint: true,
      idempotentHint: true,
      openWorldHint: false,
    },
  },
];

function searchDocs(index, query, runtimeFilter, chapterFilter, limit = 10) {
  const qLower = String(query || '').trim().toLowerCase();
  const terms = qLower ? qLower.split(/\s+/) : [];
  const runtimeLower = runtimeFilter ? String(runtimeFilter).trim().toLowerCase() : '';
  const chapterLower = chapterFilter ? String(chapterFilter).trim().toLowerCase() : '';
  const maxResults = Math.min(Math.max(Number(limit) || 10, 1), 50);

  const hits = [];
  for (const entry of index.entries || []) {
    if (
      chapterLower &&
      entry.category.toLowerCase() !== chapterLower &&
      !entry.category_title.toLowerCase().includes(chapterLower)
    ) {
      continue;
    }
    if (runtimeLower && !entry.runtime.toLowerCase().includes(runtimeLower)) {
      continue;
    }

    const nameLower = entry.name.toLowerCase();
    const searchable = [
      entry.name,
      entry.id,
      ...(entry.aliases || []),
      entry.signature,
      entry.summary,
      entry.returns || '',
      entry.errors || '',
      ...(entry.notes || []),
      entry.runtime,
    ]
      .join(' ')
      .toLowerCase();

    if (terms.every((term) => searchable.includes(term))) {
      let score = 0;
      if (qLower) {
        if (nameLower === qLower || entry.id.toLowerCase() === qLower) {
          score += 1000;
        } else if ((entry.aliases || []).some((a) => a.toLowerCase() === qLower)) {
          score += 500;
        } else if (nameLower.startsWith(qLower)) {
          score += 200;
        }
        for (const term of terms) {
          if (nameLower.includes(term)) score += 40;
          if (entry.summary.toLowerCase().includes(term)) score += 10;
        }
      }
      hits.push({
        score,
        name: entry.name,
        kind: 'entry',
        category_title: entry.category_title,
        runtime: entry.runtime,
        signature: entry.signature,
        summary: entry.summary,
        url: entry.url,
      });
    }

    for (const field of entry.fields || []) {
      const fullName = `${entry.name}.${field.name}`;
      const fullLower = fullName.toLowerCase();
      const fieldSearchable = [
        fullName,
        field.name,
        field.type,
        field.default,
        field.description,
        entry.runtime,
      ]
        .join(' ')
        .toLowerCase();
      if (terms.every((term) => fieldSearchable.includes(term))) {
        let score = 0;
        if (qLower) {
          if (fullLower === qLower) score += 950;
          else if (field.name.toLowerCase() === qLower) score += 400;
          else if (fullLower.startsWith(qLower)) score += 150;
          for (const term of terms) {
            if (fullLower.includes(term)) score += 30;
          }
        }
        hits.push({
          score,
          name: fullName,
          kind: 'field',
          category_title: entry.category_title,
          runtime: entry.runtime,
          signature: `${field.name} = ${field.type} (default: ${field.default})`,
          summary: field.description,
          url: field.url,
        });
      }
    }
  }

  hits.sort((a, b) => b.score - a.score || a.name.localeCompare(b.name));
  const total = hits.length;
  const shown = hits.slice(0, maxResults);
  if (!shown.length) {
    return `No matching Vectrune reference entries found for query '${query}'.`;
  }
  let out = `Found ${total} matching entries (showing ${shown.length}):\n\n`;
  shown.forEach((hit, idx) => {
    out += `${idx + 1}. **${hit.name}** (${hit.kind}) — ${hit.category_title} · ${hit.runtime}\n`;
    out += `   Signature: \`${hit.signature}\`\n`;
    out += `   ${hit.summary}\n`;
    out += `   URL: ${hit.url}\n\n`;
  });
  return out.trimEnd();
}

function formatEntry(entry) {
  let out = `# ${entry.name}\n\n`;
  out += `- **Chapter:** ${entry.category_title} (\`${entry.category}\`)\n`;
  out += `- **Runtime:** ${entry.runtime}\n`;
  out += `- **URL:** ${entry.url}\n`;
  if (entry.aliases && entry.aliases.length) {
    out += `- **Aliases:** ${entry.aliases.map((a) => `\`${a}\``).join(', ')}\n`;
  }
  out += `\n\`\`\`rune\n${entry.signature}\n\`\`\`\n\n${entry.summary}\n`;
  if (entry.parameters && entry.parameters.length) {
    out += '\n## Parameters\n';
    for (const p of entry.parameters) {
      out += `- \`${p.name}\`: ${p.description}\n`;
    }
  }
  if (entry.returns) {
    out += `\n## Returns / Effects\n${entry.returns}\n`;
  }
  if (entry.errors) {
    out += `\n## Errors / Edge Cases\n${entry.errors}\n`;
  }
  if (entry.fields && entry.fields.length) {
    out += '\n## Fields\n';
    for (const f of entry.fields) {
      out += `- \`${f.name}\` (\`${f.type}\`, default: \`${f.default}\`): ${f.description} — ${f.url}\n`;
    }
  }
  if (entry.notes && entry.notes.length) {
    out += '\n## Notes & Limits\n';
    for (const n of entry.notes) {
      out += `- ${n}\n`;
    }
  }
  if (entry.example) {
    out += `\n## Example\n\`\`\`rune\n${entry.example.trimEnd()}\n\`\`\`\n`;
  }
  if (entry.help) {
    out += `\n## Command Help\n\`\`\`text\n${entry.help.trimEnd()}\n\`\`\`\n`;
  }
  if (entry.sources && entry.sources.length) {
    out += `\n## Implementation Sources\n${entry.sources.map((s) => `\`${s}\``).join(', ')}\n`;
  }
  return out.trimEnd();
}

function getEntry(index, name) {
  const needle = String(name || '').trim().toLowerCase();
  const entries = index.entries || [];

  const exact = entries.find(
    (e) => e.name.toLowerCase() === needle || e.id.toLowerCase() === needle,
  );
  if (exact) return formatEntry(exact);

  const byAlias = entries.find((e) =>
    (e.aliases || []).some((a) => a.toLowerCase() === needle),
  );
  if (byAlias) return formatEntry(byAlias);

  for (const entry of entries) {
    for (const field of entry.fields || []) {
      if (`${entry.name}.${field.name}`.toLowerCase() === needle) {
        return (
          `# ${entry.name}.${field.name}\n\n` +
          `- **Parent:** ${entry.name} (${entry.url})\n` +
          `- **Chapter:** ${entry.category_title}\n` +
          `- **Runtime:** ${entry.runtime}\n` +
          `- **Type:** \`${field.type}\`\n` +
          `- **Default:** \`${field.default}\`\n` +
          `- **URL:** ${field.url}\n\n` +
          `${field.description}`
        );
      }
    }
  }
  return null;
}

function listGuides(index) {
  const guides = index.guides || [];
  let out = `Vectrune Guides (${guides.length} total):\n\n`;
  for (const g of guides) {
    out += `- **${g.label}** (\`${g.route}\`) — ${g.title}\n  ${g.description}\n  URL: ${g.url}\n`;
    if (g.sections && g.sections.length) {
      out += `  Sections: ${g.sections.map((s) => s.title).join(' · ')}\n`;
    }
    out += '\n';
  }
  return out.trimEnd();
}

function getGuide(index, route) {
  const needle = String(route || '').trim().replace(/^\/+|\/+$/g, '').toLowerCase();
  const guide = (index.guides || []).find((g) => {
    const r = g.route.toLowerCase();
    return (
      r === needle ||
      r.replace(/^docs\//, '') === needle ||
      g.label.toLowerCase() === needle ||
      g.title.toLowerCase() === needle
    );
  });
  if (!guide) return null;

  let out = `# ${guide.title}\n\n`;
  out += `- **Label:** ${guide.label}\n`;
  out += `- **Route:** \`${guide.route}\`\n`;
  out += `- **URL:** ${guide.url}\n\n${guide.description}\n`;
  for (const section of guide.sections || []) {
    out += `\n## ${section.title}\n\n`;
    for (const p of section.paragraphs || []) {
      out += `${p}\n\n`;
    }
    for (const item of section.items || []) {
      out += `- ${item}\n`;
    }
    if (section.items && section.items.length) out += '\n';
    if (section.source_code) {
      if (section.source_path) out += `Source (\`${section.source_path}\`):\n`;
      out += `\`\`\`rune\n${section.source_code.trimEnd()}\n\`\`\`\n\n`;
    }
    if (section.command) {
      out += `\`\`\`sh\n${section.command.trimEnd()}\n\`\`\`\n\n`;
    }
    for (const link of section.links || []) {
      out += `- [${link.label}](${link.url})\n`;
    }
  }
  return out.trimEnd();
}

export function handleJsonRpc(index, message) {
  if (!message || typeof message !== 'object' || Array.isArray(message)) {
    return {
      jsonrpc: '2.0',
      id: null,
      error: { code: -32600, message: 'Invalid Request' },
    };
  }
  const hasId = Object.prototype.hasOwnProperty.call(message, 'id') && message.id !== undefined;
  const method = message.method;
  if (typeof method !== 'string') {
    return hasId
      ? {
          jsonrpc: '2.0',
          id: message.id,
          error: { code: -32600, message: 'Invalid Request: missing method' },
        }
      : null;
  }
  if (!hasId || method.startsWith('notifications/')) {
    return null;
  }

  const params = message.params || {};
  if (method === 'initialize') {
    const requested = params.protocolVersion;
    const negotiated = ['2024-11-05', '2025-03-26', '2025-06-18'].includes(requested)
      ? requested
      : DEFAULT_PROTOCOL_VERSION;
    return {
      jsonrpc: '2.0',
      id: message.id,
      result: {
        protocolVersion: negotiated,
        capabilities: { tools: {} },
        serverInfo: { name: SERVER_NAME, version: SERVER_VERSION },
      },
    };
  }
  if (method === 'ping') {
    return { jsonrpc: '2.0', id: message.id, result: {} };
  }
  if (method === 'tools/list') {
    return { jsonrpc: '2.0', id: message.id, result: { tools: TOOL_DEFINITIONS } };
  }
  if (method === 'tools/call') {
    const toolName = params.name;
    const args = params.arguments || {};
    if (toolName === 'search_vectrune_docs') {
      const text = searchDocs(index, args.query, args.runtime, args.chapter, args.limit);
      return {
        jsonrpc: '2.0',
        id: message.id,
        result: { content: [{ type: 'text', text }], isError: false },
      };
    }
    if (toolName === 'get_vectrune_entry') {
      if (!args.name || !String(args.name).trim()) {
        return {
          jsonrpc: '2.0',
          id: message.id,
          result: {
            content: [{ type: 'text', text: "Parameter 'name' is required." }],
            isError: true,
          },
        };
      }
      const text = getEntry(index, args.name);
      return {
        jsonrpc: '2.0',
        id: message.id,
        result: text
          ? { content: [{ type: 'text', text }], isError: false }
          : {
              content: [
                {
                  type: 'text',
                  text: `No Vectrune reference entry found for '${args.name}'. Try search_vectrune_docs to find matching symbols.`,
                },
              ],
              isError: true,
            },
      };
    }
    if (toolName === 'list_vectrune_guides') {
      return {
        jsonrpc: '2.0',
        id: message.id,
        result: { content: [{ type: 'text', text: listGuides(index) }], isError: false },
      };
    }
    if (toolName === 'get_vectrune_guide') {
      if (!args.route || !String(args.route).trim()) {
        return {
          jsonrpc: '2.0',
          id: message.id,
          result: {
            content: [{ type: 'text', text: "Parameter 'route' is required." }],
            isError: true,
          },
        };
      }
      const text = getGuide(index, args.route);
      return {
        jsonrpc: '2.0',
        id: message.id,
        result: text
          ? { content: [{ type: 'text', text }], isError: false }
          : {
              content: [
                {
                  type: 'text',
                  text: `No Vectrune guide found for '${args.route}'. Call list_vectrune_guides to see available guides.`,
                },
              ],
              isError: true,
            },
      };
    }
    return {
      jsonrpc: '2.0',
      id: message.id,
      error: { code: -32602, message: `Unknown tool: ${toolName}` },
    };
  }

  return {
    jsonrpc: '2.0',
    id: message.id,
    error: { code: -32601, message: `Method not found: ${method}` },
  };
}

async function loadIndex(env) {
  const url = (env && env.DOCS_INDEX_URL) || DEFAULT_DOCS_INDEX_URL;
  const ttlMs = Number(env && env.CACHE_TTL_SECONDS)
    ? Number(env.CACHE_TTL_SECONDS) * 1000
    : DEFAULT_CACHE_TTL_MS;
  const now = Date.now();

  if (memoryCache.index && memoryCache.url === url && now - memoryCache.fetchedAt < ttlMs) {
    return memoryCache.index;
  }

  const headers = { 'User-Agent': `${SERVER_NAME}/${SERVER_VERSION}` };
  if (memoryCache.url === url && memoryCache.etag) {
    headers['If-None-Match'] = memoryCache.etag;
  }

  const response = await fetch(url, {
    headers,
    cf: { cacheEverything: true, cacheTtl: Math.floor(ttlMs / 1000) },
  });

  if (response.status === 304 && memoryCache.index && memoryCache.url === url) {
    memoryCache.fetchedAt = now;
    return memoryCache.index;
  }
  if (!response.ok) {
    if (memoryCache.index && memoryCache.url === url) {
      return memoryCache.index;
    }
    throw new Error(`Failed to fetch ${url}: HTTP ${response.status}`);
  }

  const index = await response.json();
  memoryCache = {
    url,
    etag: response.headers.get('etag'),
    fetchedAt: now,
    index,
  };
  return index;
}

function jsonResponse(body, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: {
      'Content-Type': 'application/json; charset=utf-8',
      ...CORS_HEADERS,
    },
  });
}

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    if (request.method === 'OPTIONS') {
      return new Response(null, { status: 204, headers: CORS_HEADERS });
    }

    const allowedPaths = new Set(['/', '/mcp', '/mcp/']);
    if (!allowedPaths.has(url.pathname)) {
      return jsonResponse({ error: 'Not found. Send MCP JSON-RPC POST requests to / or /mcp.' }, 404);
    }

    if (request.method === 'GET') {
      return jsonResponse({
        name: SERVER_NAME,
        version: SERVER_VERSION,
        protocol: 'MCP Streamable HTTP (JSON-RPC 2.0 over POST)',
        docs_index: (env && env.DOCS_INDEX_URL) || DEFAULT_DOCS_INDEX_URL,
        tools: TOOL_DEFINITIONS.map((t) => t.name),
      });
    }

    if (request.method !== 'POST') {
      return jsonResponse({ error: 'Method not allowed. Use POST for MCP JSON-RPC.' }, 405);
    }

    let payload;
    try {
      payload = await request.json();
    } catch (err) {
      return jsonResponse(
        { jsonrpc: '2.0', id: null, error: { code: -32700, message: `Parse error: ${err.message}` } },
        400,
      );
    }

    let index;
    try {
      index = await loadIndex(env);
    } catch (err) {
      return jsonResponse(
        { jsonrpc: '2.0', id: null, error: { code: -32603, message: err.message } },
        502,
      );
    }

    if (Array.isArray(payload)) {
      const responses = payload
        .map((item) => handleJsonRpc(index, item))
        .filter((item) => item !== null);
      if (!responses.length) {
        return new Response(null, { status: 202, headers: CORS_HEADERS });
      }
      return jsonResponse(responses, 200);
    }

    const result = handleJsonRpc(index, payload);
    if (result === null) {
      return new Response(null, { status: 202, headers: CORS_HEADERS });
    }
    return jsonResponse(result, 200);
  },
};
