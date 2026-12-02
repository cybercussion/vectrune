// ============================================================================
// Browser & Logic-Test bridge to @vectrune/rune-emulator
// Registers `rune.emulate`, `rune.emulate_reset`, `rune.hmac_sha256`, `rune.base64`
// into `coreFunctions` without introducing circular imports.
// ============================================================================

import { coreFunctions } from './core_expression';
import {
  parse,
  createRestApp,
  hmacSha256Encoded,
  bytesToBase64,
  type RestEmulatorApp,
} from '../../rune-emulator/src/rest';
import { signHs256Jwt, parseStringList } from '../../rune-emulator/src/engine/auth';

let cachedSource = '';
let cachedApp: RestEmulatorApp | null = null;

function getOrBuildApp(source: string): RestEmulatorApp {
  if (cachedApp && cachedSource === source) {
    return cachedApp;
  }
  const doc = parse(source);
  cachedApp = createRestApp(doc);
  cachedSource = source;
  return cachedApp;
}

export function resetRuneEmulator(): boolean {
  if (cachedApp) {
    cachedApp.resetRateLimits();
  }
  cachedSource = '';
  cachedApp = null;
  return true;
}

function utf8(s: string): Uint8Array {
  if (typeof TextEncoder !== 'undefined') return new TextEncoder().encode(s);
  const out: number[] = [];
  for (let i = 0; i < s.length; i++) out.push(s.charCodeAt(i) & 0xff);
  return new Uint8Array(out);
}

export function encodeBase64String(s: unknown): string {
  return bytesToBase64(utf8(String(s ?? '')));
}

function mintJwtForScheme(
  app: RestEmulatorApp,
  schemeName: string,
  username: string,
  password: string,
): string | null {
  const scheme = app.document.authSchemes[schemeName];
  if (!scheme) return null;
  const ep = String(scheme.kv.token_endpoint ?? '').trim().replace(/^["']|["']$/g, '');
  if (ep) {
    const res = app.request({
      method: 'POST',
      path: ep,
      body: JSON.stringify({ username, password }),
    });
    if (res.status === 200 && res.body && typeof res.body === 'object' && 'token' in res.body) {
      return String((res.body as { token: string }).token);
    }
    return null;
  }
  const matched = scheme.users.find(
    u => String(u.username ?? '') === username && String(u.password ?? '') === password,
  );
  if (!matched) return null;
  const nowSec = Math.floor(Date.now() / 1000);
  const expSec = Number(scheme.kv.expiration ?? 3600) || 3600;
  const roles = parseStringList(matched.roles);
  const scopes = parseStringList(matched.scopes);
  const payload: Record<string, unknown> = {
    sub: username,
    iat: nowSec,
    exp: nowSec + expSec,
    roles,
    scope: scopes.join(' '),
    scopes,
  };
  const iss = String(scheme.kv.issuer ?? '').trim().replace(/^["']|["']$/g, '');
  const aud = String(scheme.kv.audience ?? '').trim().replace(/^["']|["']$/g, '');
  if (iss) payload.iss = iss;
  if (aud) payload.aud = aud;
  const secret = String(scheme.kv.secret ?? 'vectrune-emulator-secret').trim().replace(/^["']|["']$/g, '');
  return signHs256Jwt(payload, secret);
}

export function emulateRuneRequest(source: unknown, reqObj: unknown): Record<string, unknown> {
  const src = String(source ?? '');
  const rawReq = (reqObj && typeof reqObj === 'object' ? reqObj : {}) as Record<string, unknown>;
  try {
    const app = getOrBuildApp(src);
    const headers: Record<string, string> = {};
    if (rawReq.headers && typeof rawReq.headers === 'object') {
      for (const [k, v] of Object.entries(rawReq.headers as Record<string, unknown>)) {
        if (v != null) headers[k] = String(v);
      }
    }

    // Optional helper: exchange username/password for a real HS256 JWT via the scheme's config/token_endpoint
    if (rawReq.jwt_login && typeof rawReq.jwt_login === 'object') {
      const login = rawReq.jwt_login as Record<string, unknown>;
      const tok = mintJwtForScheme(
        app,
        String(login.scheme ?? ''),
        String(login.username ?? ''),
        String(login.password ?? ''),
      );
      headers['Authorization'] = tok ? `Bearer ${tok}` : 'Bearer invalid.jwt.credentials';
    }

    const res = app.request({
      method: String(rawReq.method ?? 'GET'),
      path: String(rawReq.path ?? '/'),
      body: rawReq.body != null ? String(rawReq.body) : undefined,
      headers,
      clientIp: rawReq.client_ip != null ? String(rawReq.client_ip) : undefined,
    });

    const respHeaders = res.headers ?? {};
    const headerLines = Object.entries(respHeaders).map(([k, v]) => `${k}: ${v}`);
    const isJson = res.body !== null && typeof res.body === 'object';
    const bodyText =
      res.body === null || res.body === undefined
        ? ''
        : isJson
          ? JSON.stringify(res.body, null, 2)
          : String(res.body);

    return {
      status: res.status,
      headers: respHeaders,
      header_lines: headerLines,
      body: res.body,
      body_text: bodyText,
      is_json: isJson,
      auth: res.auth ?? {
        authenticated: false,
        scheme: '',
        type: 'anonymous',
        sub: '',
        roles: [],
        scopes: [],
        claims: {},
      },
      logs: res.logs ?? [],
    };
  } catch (err) {
    const msg = err instanceof Error ? err.message : String(err);
    return {
      status: 500,
      headers: { 'Content-Type': 'application/json' },
      header_lines: ['Content-Type: application/json'],
      body: { error: msg },
      body_text: JSON.stringify({ error: msg }, null, 2),
      is_json: true,
      auth: {
        authenticated: false,
        scheme: '',
        type: 'anonymous',
        sub: '',
        roles: [],
        scopes: [],
        claims: {},
      },
      logs: [],
    };
  }
}

coreFunctions['rune.emulate'] = emulateRuneRequest;
coreFunctions['rune.emulate_reset'] = resetRuneEmulator;
coreFunctions['rune.hmac_sha256'] = (secret: unknown, body: unknown, enc: unknown) =>
  hmacSha256Encoded(String(secret ?? ''), String(body ?? ''), String(enc ?? 'hex'));
coreFunctions['rune.base64'] = encodeBase64String;
