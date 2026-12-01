// ============================================================================
// Lightweight zero-dependency GraphQL executor for rune-emulator & rune-web.
// Supports queries, mutations, arguments, $variables, aliases, field projection,
// per-resolver roles/scopes, and injected auth.* context.
// ============================================================================

import type { GraphqlField, RuneDocument } from '../types';
import { anonymousAuth, createRequestContext, type AuthContext, type MockResponse } from './context';
import { executeSteps } from './executor';

interface ParsedCall {
  alias: string;
  name: string;
  args: Record<string, unknown>;
  selection: string[];
}

function stripComments(src: string): string {
  return src.replace(/#[^\n]*/g, '');
}

function skipWs(src: string, i: number): number {
  while (i < src.length && /[\s,]/.test(src[i])) i++;
  return i;
}

function readIdent(src: string, i: number): [string, number] {
  const start = i;
  while (i < src.length && /[A-Za-z0-9_]/.test(src[i])) i++;
  return [src.slice(start, i), i];
}

function readValue(src: string, i: number, vars: Record<string, unknown>): [unknown, number] {
  i = skipWs(src, i);
  if (i >= src.length) return [null, i];
  const ch = src[i];
  if (ch === '$') {
    const [vname, next] = readIdent(src, i + 1);
    return [vars[vname], next];
  }
  if (ch === '"') {
    let out = '';
    i++;
    while (i < src.length && src[i] !== '"') {
      if (src[i] === '\\' && i + 1 < src.length) {
        const esc = src[i + 1];
        out += esc === 'n' ? '\n' : esc === 't' ? '\t' : esc;
        i += 2;
      } else {
        out += src[i++];
      }
    }
    if (src[i] === '"') i++;
    return [out, i];
  }
  if (ch === '[') {
    const arr: unknown[] = [];
    i++;
    while (i < src.length) {
      i = skipWs(src, i);
      if (src[i] === ']') { i++; break; }
      const [val, next] = readValue(src, i, vars);
      arr.push(val);
      i = next;
    }
    return [arr, i];
  }
  if (ch === '{') {
    const obj: Record<string, unknown> = {};
    i++;
    while (i < src.length) {
      i = skipWs(src, i);
      if (src[i] === '}') { i++; break; }
      const [k, afterK] = readIdent(src, i);
      i = skipWs(src, afterK);
      if (src[i] === ':') i++;
      const [val, next] = readValue(src, i, vars);
      if (k) obj[k] = val;
      i = next;
    }
    return [obj, i];
  }
  const numMatch = src.slice(i).match(/^-?(?:0|[1-9]\d*)(?:\.\d+)?/);
  if (numMatch) return [Number(numMatch[0]), i + numMatch[0].length];
  const [word, next] = readIdent(src, i);
  if (word === 'true') return [true, next];
  if (word === 'false') return [false, next];
  if (word === 'null') return [null, next];
  return [word, next];
}

function readSelectionFields(src: string, i: number): [string[], number] {
  const fields: string[] = [];
  if (src[i] !== '{') return [fields, i];
  i++;
  while (i < src.length) {
    i = skipWs(src, i);
    if (i >= src.length || src[i] === '}') { i++; break; }
    const [name, afterName] = readIdent(src, i);
    if (!name) { i++; continue; }
    i = skipWs(src, afterName);
    if (src[i] === ':') {
      const [realName, afterReal] = readIdent(src, skipWs(src, i + 1));
      if (realName) fields.push(realName);
      i = skipWs(src, afterReal);
    } else {
      fields.push(name);
    }
    if (src[i] === '{') {
      let depth = 1;
      i++;
      while (i < src.length && depth > 0) {
        if (src[i] === '{') depth++;
        else if (src[i] === '}') depth--;
        i++;
      }
    }
  }
  return [fields, i];
}

function parseGraphqlOperation(
  source: string,
  variables: Record<string, unknown>,
): { kind: 'query' | 'mutation'; calls: ParsedCall[] } {
  const src = stripComments(source).trim();
  let i = skipWs(src, 0);
  let kind: 'query' | 'mutation' = 'query';

  if (src.slice(i).startsWith('mutation')) {
    kind = 'mutation';
    i += 'mutation'.length;
  } else if (src.slice(i).startsWith('query')) {
    kind = 'query';
    i += 'query'.length;
  }

  // Skip optional operation name and ($var: Type) header until opening '{'
  const openBrace = src.indexOf('{', i);
  if (openBrace < 0) {
    throw new Error('GraphQL query must contain a selection set "{ ... }".');
  }
  i = openBrace + 1;

  const calls: ParsedCall[] = [];
  while (i < src.length) {
    i = skipWs(src, i);
    if (i >= src.length || src[i] === '}') break;
    const [first, afterFirst] = readIdent(src, i);
    if (!first) { i++; continue; }
    let alias = first;
    let name = first;
    i = skipWs(src, afterFirst);
    if (src[i] === ':') {
      const [actual, afterActual] = readIdent(src, skipWs(src, i + 1));
      name = actual || first;
      i = skipWs(src, afterActual);
    }
    const args: Record<string, unknown> = {};
    if (src[i] === '(') {
      i++;
      while (i < src.length) {
        i = skipWs(src, i);
        if (src[i] === ')') { i++; break; }
        const [argName, afterArg] = readIdent(src, i);
        i = skipWs(src, afterArg);
        if (src[i] === ':') i++;
        const [argVal, afterVal] = readValue(src, i, variables);
        if (argName) args[argName] = argVal;
        i = afterVal;
      }
    }
    i = skipWs(src, i);
    let selection: string[] = [];
    if (src[i] === '{') {
      const [sel, afterSel] = readSelectionFields(src, i);
      selection = sel;
      i = afterSel;
    }
    calls.push({ alias, name, args, selection });
  }

  if (calls.length === 0) {
    throw new Error('GraphQL selection set is empty.');
  }
  return { kind, calls };
}

function projectValue(val: unknown, selection: string[]): unknown {
  if (val == null || selection.length === 0) return val;
  if (Array.isArray(val)) return val.map(item => projectValue(item, selection));
  if (typeof val === 'object') {
    const rec = val as Record<string, unknown>;
    const out: Record<string, unknown> = {};
    for (const key of selection) {
      if (key === '__typename') out.__typename = 'Object';
      else if (key in rec) out[key] = rec[key];
      else out[key] = null;
    }
    return out;
  }
  return val;
}

function checkFieldAuth(field: GraphqlField, auth: AuthContext): string | null {
  const reqRoles = field.roles ?? [];
  const reqScopes = field.scopes ?? [];
  if (reqRoles.length === 0 && reqScopes.length === 0) return null;
  if (!auth.authenticated) return 'Unauthorized';
  if (reqRoles.length > 0 && !reqRoles.some(r => auth.roles.includes(r))) {
    return `Forbidden: missing required role (${reqRoles.join(' or ')})`;
  }
  if (reqScopes.length > 0) {
    const missing = reqScopes.filter(s => !auth.scopes.includes(s));
    if (missing.length > 0) {
      return `Forbidden: missing required scope(s): ${missing.join(', ')}`;
    }
  }
  return null;
}

export function executeGraphqlLite(
  doc: RuneDocument,
  fileStore: Record<string, unknown[]>,
  memoryStore: Record<string, unknown>,
  auth: AuthContext = anonymousAuth(),
  payload: { query?: unknown; variables?: unknown; operationName?: unknown },
): MockResponse {
  if (!payload || typeof payload.query !== 'string' || !payload.query.trim()) {
    return {
      status: 400,
      headers: { 'Content-Type': 'application/json' },
      body: { errors: [{ message: 'GraphQL request requires a non-empty "query" string.' }] },
      auth,
      logs: [],
    };
  }
  const variables =
    payload.variables && typeof payload.variables === 'object' && !Array.isArray(payload.variables)
      ? (payload.variables as Record<string, unknown>)
      : {};

  let parsed: { kind: 'query' | 'mutation'; calls: ParsedCall[] };
  try {
    parsed = parseGraphqlOperation(payload.query, variables);
  } catch (err) {
    return {
      status: 400,
      headers: { 'Content-Type': 'application/json' },
      body: { errors: [{ message: err instanceof Error ? err.message : String(err) }] },
      auth,
      logs: [],
    };
  }

  const data: Record<string, unknown> = {};
  const errors: Array<{ message: string; path: string[] }> = [];
  const logs: string[] = [];

  for (const call of parsed.calls) {
    if (parsed.kind === 'query' && call.name === 'health') {
      data[call.alias] = 'OK';
      continue;
    }
    const field = doc.graphql.fields.find(f => f.kind === parsed.kind && f.name === call.name);
    if (!field) {
      data[call.alias] = null;
      errors.push({
        message: `Unknown GraphQL ${parsed.kind} field "${call.name}"`,
        path: [call.alias],
      });
      continue;
    }
    const authErr = checkFieldAuth(field, auth);
    if (authErr) {
      data[call.alias] = null;
      errors.push({ message: authErr, path: [call.alias] });
      continue;
    }
    const reqCtx = createRequestContext(
      { method: 'GRAPHQL', path: '/graphql' },
      {},
      doc.schemas,
      fileStore,
      memoryStore,
      auth,
    );
    Object.assign(reqCtx.state, call.args);
    try {
      executeSteps(field.run, reqCtx);
      logs.push(...reqCtx.logs);
      if (reqCtx.response && reqCtx.response.status >= 400) {
        data[call.alias] = null;
        const msg =
          typeof reqCtx.response.body === 'string'
            ? reqCtx.response.body
            : JSON.stringify(reqCtx.response.body);
        errors.push({ message: msg, path: [call.alias] });
      } else {
        data[call.alias] = projectValue(reqCtx.response?.body ?? null, call.selection);
      }
    } catch (err) {
      data[call.alias] = null;
      errors.push({
        message: err instanceof Error ? err.message : String(err),
        path: [call.alias],
      });
    }
  }

  const body: Record<string, unknown> = { data };
  if (errors.length > 0) body.errors = errors;
  return {
    status: 200,
    headers: { 'Content-Type': 'application/json' },
    body,
    auth,
    logs,
  };
}
