// ============================================================================
// Mock API router — matches requests to @Route sections and executes them
// with full @Authentication, RBAC/scopes, CORS, and rate_limit parity.
// ============================================================================

import type { AppSection, AuthSchemeSection, RouteSection, SchemaSection } from '../types';
import type { AuthContext, MockRequest, MockResponse } from './context';
import { anonymousAuth, createRequestContext } from './context';
import { executeSteps } from './executor';
import {
  buildCorsHeaders,
  EmulatorRateLimiter,
  enforceRouteAuth,
  resolveRateLimitPolicy,
  tryHandleTokenEndpoint,
} from './auth';

// ---------------------------------------------------------------------------
// Path matching — extract params from /users/{id} style patterns
// ---------------------------------------------------------------------------

export function matchPath(
  pattern: string,
  requestPath: string,
): Record<string, string> | null {
  const normPattern = pattern.replace(/\/$/, '') || '/';
  const normRequest = requestPath.split('?')[0].replace(/\/$/, '') || '/';

  const patternParts = normPattern.split('/');
  const requestParts = normRequest.split('/');

  if (patternParts.length !== requestParts.length) return null;

  const params: Record<string, string> = {};

  for (let i = 0; i < patternParts.length; i++) {
    const pat = patternParts[i];
    const req = requestParts[i];

    if (pat.startsWith('{') && pat.endsWith('}')) {
      const paramName = pat.slice(1, -1);
      params[paramName] = req;
    } else if (pat.toLowerCase() !== req.toLowerCase()) {
      return null;
    }
  }

  return params;
}

// ---------------------------------------------------------------------------
// Find the matching route (supports GET/POST/PUT/PATCH/DELETE and CRUD)
// ---------------------------------------------------------------------------

export function findMatchingRoute(
  routes: RouteSection[],
  req: MockRequest,
): { route: RouteSection; params: Record<string, string>; crudAction?: string } | null {
  const method = req.method.toUpperCase();

  for (const route of routes) {
    const rMethod = route.method.toUpperCase();
    if (rMethod === 'CRUD') {
      const base = route.path.replace(/\/$/, '') || '/';
      const colParams = matchPath(base, req.path);
      if (colParams !== null && (method === 'GET' || method === 'POST')) {
        return { route, params: colParams, crudAction: method === 'GET' ? 'list' : 'create' };
      }
      const itemParams = matchPath(`${base}/{id}`, req.path);
      if (itemParams !== null && (method === 'GET' || method === 'PUT' || method === 'PATCH' || method === 'DELETE')) {
        return { route, params: itemParams, crudAction: method.toLowerCase() };
      }
      continue;
    }
    if (rMethod !== method) continue;
    const params = matchPath(route.path, req.path);
    if (params !== null) {
      return { route, params };
    }
  }

  return null;
}

// ---------------------------------------------------------------------------
// Execute a matched route
// ---------------------------------------------------------------------------

export function executeRoute(
  route: RouteSection,
  pathParams: Record<string, string>,
  req: MockRequest,
  schemas: Record<string, SchemaSection>,
  fileStore: Record<string, unknown[]>,
  memoryStore: Record<string, unknown>,
  auth: AuthContext = anonymousAuth(),
): MockResponse {
  const ctx = createRequestContext(req, pathParams, schemas, fileStore, memoryStore, auth);
  executeSteps(route.run, ctx);

  return ctx.response ?? { status: 200, body: null, auth, logs: ctx.logs };
}

function executeCrudRoute(
  route: RouteSection,
  action: string,
  params: Record<string, string>,
  req: MockRequest,
  memoryStore: Record<string, unknown>,
  auth: AuthContext,
): MockResponse {
  const key = `__crud_${route.path}`;
  if (!Array.isArray(memoryStore[key])) memoryStore[key] = [];
  const items = memoryStore[key] as Record<string, unknown>[];
  if (action === 'list') {
    return { status: 200, body: items, auth, logs: [] };
  }
  if (action === 'create') {
    let parsed: Record<string, unknown> = {};
    try { parsed = JSON.parse(req.body ?? '{}'); } catch { parsed = {}; }
    if (!parsed.id) parsed.id = String(items.length + 1);
    items.push(parsed);
    return { status: 201, body: parsed, auth, logs: [] };
  }
  const id = params.id;
  const idx = items.findIndex(item => String(item.id) === String(id));
  if (action === 'get') {
    return idx >= 0
      ? { status: 200, body: items[idx], auth, logs: [] }
      : { status: 404, body: { error: 'Not found', id }, auth, logs: [] };
  }
  if (action === 'put' || action === 'patch') {
    let parsed: Record<string, unknown> = {};
    try { parsed = JSON.parse(req.body ?? '{}'); } catch { parsed = {}; }
    if (idx < 0) return { status: 404, body: { error: 'Not found', id }, auth, logs: [] };
    items[idx] = { ...items[idx], ...parsed, id };
    return { status: 200, body: items[idx], auth, logs: [] };
  }
  if (action === 'delete') {
    if (idx < 0) return { status: 404, body: { error: 'Not found', id }, auth, logs: [] };
    const [removed] = items.splice(idx, 1);
    return { status: 200, body: { deleted: true, item: removed }, auth, logs: [] };
  }
  return { status: 405, body: { error: 'Method not allowed' }, auth, logs: [] };
}

// ---------------------------------------------------------------------------
// Main handleRequest entry point
// ---------------------------------------------------------------------------

export interface AppState {
  app?: AppSection | null;
  routes: RouteSection[];
  schemas: Record<string, SchemaSection>;
  authSchemes?: Record<string, AuthSchemeSection>;
  rateLimiter?: EmulatorRateLimiter;
  fileStore: Record<string, unknown[]>;
  memoryStore: Record<string, unknown>;
}

export function handleRequest(state: AppState, req: MockRequest): MockResponse {
  const app = state.app ?? null;
  const authSchemes = state.authSchemes ?? {};
  const corsHeaders = buildCorsHeaders(app, req);

  // 1. Check built-in JWT token_endpoint routes
  const tokenResp = tryHandleTokenEndpoint(authSchemes, req);
  if (tokenResp) {
    tokenResp.headers = { ...corsHeaders, ...(tokenResp.headers ?? {}) };
    return tokenResp;
  }

  // 2. Match @Route
  const match = findMatchingRoute(state.routes, req);
  if (!match) {
    return {
      status: 404,
      headers: { ...corsHeaders, 'Content-Type': 'text/plain; charset=utf-8' },
      body: `Route not found: ${req.method.toUpperCase()} ${req.path}`,
      auth: anonymousAuth(),
      logs: [],
    };
  }

  // 3. Enforce @Authentication + RBAC roles + scopes
  const authResult = enforceRouteAuth(match.route, app, authSchemes, req);
  if (!authResult.ok) {
    authResult.response.headers = { ...corsHeaders, ...(authResult.response.headers ?? {}) };
    return authResult.response;
  }
  const auth = authResult.auth;

  // 4. Enforce global or per-route rate_limit (inherited limits share the app bucket)
  const rlHeaders: Record<string, string> = {};
  const rlPolicy = resolveRateLimitPolicy(match.route, app);
  if (rlPolicy && state.rateLimiter) {
    const bucketScope =
      match.route.meta.rate_limit !== undefined
        ? `${match.route.method.toUpperCase()} ${match.route.path}`
        : '__app__';
    const rlCheck = state.rateLimiter.check(bucketScope, rlPolicy, req, auth);
    Object.assign(rlHeaders, rlCheck.headers);
    if (!rlCheck.allowed) {
      return {
        status: 429,
        headers: { ...corsHeaders, ...rlHeaders, 'Content-Type': 'application/json' },
        body: {
          error: 'Too Many Requests',
          limit: rlPolicy.requests,
          window: rlPolicy.window,
          retry_after: Number(rlHeaders['Retry-After'] ?? rlPolicy.window),
        },
        auth,
        logs: [],
      };
    }
  }

  // 5. Execute route handler (or CRUD expansion)
  const resp = match.crudAction
    ? executeCrudRoute(match.route, match.crudAction, match.params, req, state.memoryStore, auth)
    : executeRoute(
        match.route,
        match.params,
        req,
        state.schemas,
        state.fileStore,
        state.memoryStore,
        auth,
      );

  const isJson = resp.body !== null && typeof resp.body === 'object';
  resp.headers = {
    ...corsHeaders,
    ...rlHeaders,
    'Content-Type': isJson ? 'application/json' : 'text/plain; charset=utf-8',
    ...(resp.headers ?? {}),
  };
  resp.auth = auth;
  return resp;
}
