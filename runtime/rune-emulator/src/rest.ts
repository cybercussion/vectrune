// ============================================================================
// Lightweight REST-only entry for @vectrune/rune-emulator (zero graphql dep).
// Used by runtime/rune-web to power `rune.emulate(...)` in browser apps & tests.
// ============================================================================

import { parseSections } from './parser/section-parser';
import { handleRequest } from './engine/mock-api';
import { executeSteps } from './engine/executor';
import { createRequestContext } from './engine/context';
import { EmulatorRateLimiter, hmacSha256Encoded, bytesToBase64 } from './engine/auth';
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
