// ============================================================================
// Lightweight REST-only entry for @vectrune/rune-emulator (zero graphql dep).
// Used by runtime/rune-web to power `rune.emulate(...)` in browser apps & tests.
// ============================================================================

import { parseSections } from './parser/section-parser';
import { handleRequest } from './engine/mock-api';
import { executeSteps } from './engine/executor';
import { createRequestContext } from './engine/context';
import {
  buildCorsHeaders,
  EmulatorRateLimiter,
  enforceRouteAuth,
  hmacSha256Encoded,
  bytesToBase64,
  resolveRateLimitPolicy,
  tryHandleTokenEndpoint,
} from './engine/auth';
import { executeGraphqlLite } from './engine/graphql_lite';
import type { MockRequest, MockResponse } from './engine/context';

export { parseSections as parse, hmacSha256Encoded, bytesToBase64 };
export type { MockRequest, MockResponse };

export interface RestEmulatorApp {
  document: ReturnType<typeof parseSections>;
  request(req: MockRequest): MockResponse;
  resetRateLimits(): void;
  fileStore: Record<string, unknown[]>;
  memoryStore: Record<string, unknown>;
}

export function createRestApp(
  doc: ReturnType<typeof parseSections>,
  seed: { files?: Record<string, unknown[]>; memory?: Record<string, unknown> } = {},
): RestEmulatorApp {
  const fileStore: Record<string, unknown[]> = Object.assign({}, seed.files ?? {});
  const memoryStore: Record<string, unknown> = {};
  for (const [name, value] of Object.entries(doc.rawSections)) {
    if (name.startsWith('Memory/')) {
      memoryStore[name.slice('Memory/'.length)] = JSON.parse(JSON.stringify(value.record ?? value));
    } else if (name === 'Memory') {
      Object.assign(memoryStore, JSON.parse(JSON.stringify(value)));
    }
  }
  Object.assign(memoryStore, seed.memory ?? {});
  const rateLimiter = new EmulatorRateLimiter();

  if (doc.app && doc.app.run.length > 0) {
    const mockReq = { method: 'INTERNAL', path: '/_init' };
    const ctx = createRequestContext(mockReq, {}, doc.schemas, fileStore, memoryStore);
    executeSteps(doc.app.run, ctx);
  }

  return {
    document: doc,
    fileStore,
    memoryStore,
    resetRateLimits() {
      rateLimiter.reset();
    },
    request(req: MockRequest): MockResponse {
      const cleanPath = req.path.split('?')[0].replace(/\/$/, '') || '/';
      if (doc.graphql.fields.length > 0 && req.method.toUpperCase() === 'POST' && cleanPath === '/graphql') {
        const corsHeaders = buildCorsHeaders(doc.app, req);
        const syntheticRoute = { method: 'POST', path: '/graphql', run: [], meta: {} };
        const authRes = enforceRouteAuth(syntheticRoute, doc.app, doc.authSchemes, req);
        if (!authRes.ok) {
          authRes.response.headers = { ...corsHeaders, ...(authRes.response.headers ?? {}) };
          return authRes.response;
        }
        const rlHeaders: Record<string, string> = {};
        const rlPolicy = resolveRateLimitPolicy(syntheticRoute, doc.app);
        if (rlPolicy) {
          const rlCheck = rateLimiter.check('__app__', rlPolicy, req, authRes.auth);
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
              auth: authRes.auth,
              logs: [],
            };
          }
        }
        let payload: { query?: unknown; variables?: unknown; operationName?: unknown } = {};
        try {
          payload = JSON.parse(req.body ?? '{}');
        } catch {
          return {
            status: 400,
            headers: { ...corsHeaders, ...rlHeaders, 'Content-Type': 'application/json' },
            body: { errors: [{ message: 'GraphQL request body must be valid JSON.' }] },
            auth: authRes.auth,
            logs: [],
          };
        }
        const resp = executeGraphqlLite(doc, fileStore, memoryStore, authRes.auth, payload);
        resp.headers = { ...corsHeaders, ...rlHeaders, ...(resp.headers ?? {}) };
        return resp;
      }

      const tokenResp = tryHandleTokenEndpoint(doc.authSchemes, req);
      if (tokenResp) {
        tokenResp.headers = { ...buildCorsHeaders(doc.app, req), ...(tokenResp.headers ?? {}) };
        return tokenResp;
      }

      return handleRequest(
        {
          app: doc.app,
          routes: doc.routes,
          schemas: doc.schemas,
          authSchemes: doc.authSchemes,
          rateLimiter,
          fileStore,
          memoryStore,
        },
        req,
      );
    },
  };
}
