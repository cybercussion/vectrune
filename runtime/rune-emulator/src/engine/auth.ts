// ============================================================================
// REST Authentication (7 schemes), RBAC/Scopes, CORS, and Rate Limiting
// Mirrors native Rust src/apps/rest/auth.rs synchronously for browser & tests.
// ============================================================================

import type { AppSection, AuthSchemeSection, RouteSection } from '../types';
import { anonymousAuth, type AuthContext, type MockRequest, type MockResponse } from './context';

// ---------------------------------------------------------------------------
// Minimal synchronous SHA-256 + RFC 2104 HMAC-SHA256 + Base64/Base64URL
// ---------------------------------------------------------------------------

const K256 = new Uint32Array([
  0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
  0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
  0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
  0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
  0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
  0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
  0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
  0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
]);

function utf8Bytes(str: string): Uint8Array {
  if (typeof TextEncoder !== 'undefined') return new TextEncoder().encode(str);
  const out: number[] = [];
  for (let i = 0; i < str.length; i++) {
    let c = str.charCodeAt(i);
    if (c < 0x80) out.push(c);
    else if (c < 0x800) out.push(0xc0 | (c >> 6), 0x80 | (c & 0x3f));
    else out.push(0xe0 | (c >> 12), 0x80 | ((c >> 6) & 0x3f), 0x80 | (c & 0x3f));
  }
  return new Uint8Array(out);
}

function sha256Bytes(data: Uint8Array): Uint8Array {
  const bitLen = data.length * 8;
  const paddedLen = Math.ceil((data.length + 9) / 64) * 64;
  const buf = new Uint8Array(paddedLen);
  buf.set(data);
  buf[data.length] = 0x80;
  const dv = new DataView(buf.buffer);
  dv.setUint32(paddedLen - 8, Math.floor(bitLen / 0x100000000), false);
  dv.setUint32(paddedLen - 4, bitLen >>> 0, false);

  let h0 = 0x6a09e667, h1 = 0xbb67ae85, h2 = 0x3c6ef372, h3 = 0xa54ff53a;
  let h4 = 0x510e527f, h5 = 0x9b05688c, h6 = 0x1f83d9ab, h7 = 0x5be0cd19;
  const w = new Uint32Array(64);

  for (let off = 0; off < paddedLen; off += 64) {
    for (let i = 0; i < 16; i++) w[i] = dv.getUint32(off + i * 4, false);
    for (let i = 16; i < 64; i++) {
      const s0 = ((w[i - 15] >>> 7) | (w[i - 15] << 25)) ^ ((w[i - 15] >>> 18) | (w[i - 15] << 14)) ^ (w[i - 15] >>> 3);
      const s1 = ((w[i - 2] >>> 17) | (w[i - 2] << 15)) ^ ((w[i - 2] >>> 19) | (w[i - 2] << 13)) ^ (w[i - 2] >>> 10);
      w[i] = (w[i - 16] + s0 + w[i - 7] + s1) >>> 0;
    }
    let a = h0, b = h1, c = h2, d = h3, e = h4, f = h5, g = h6, h = h7;
    for (let i = 0; i < 64; i++) {
      const S1 = ((e >>> 6) | (e << 26)) ^ ((e >>> 11) | (e << 21)) ^ ((e >>> 25) | (e << 7));
      const ch = (e & f) ^ (~e & g);
      const t1 = (h + S1 + ch + K256[i] + w[i]) >>> 0;
      const S0 = ((a >>> 2) | (a << 30)) ^ ((a >>> 13) | (a << 19)) ^ ((a >>> 22) | (a << 10));
      const maj = (a & b) ^ (a & c) ^ (b & c);
      const t2 = (S0 + maj) >>> 0;
      h = g; g = f; f = e; e = (d + t1) >>> 0;
      d = c; c = b; b = a; a = (t1 + t2) >>> 0;
    }
    h0 = (h0 + a) >>> 0; h1 = (h1 + b) >>> 0; h2 = (h2 + c) >>> 0; h3 = (h3 + d) >>> 0;
    h4 = (h4 + e) >>> 0; h5 = (h5 + f) >>> 0; h6 = (h6 + g) >>> 0; h7 = (h7 + h) >>> 0;
  }

  const out = new Uint8Array(32);
  const odv = new DataView(out.buffer);
  [h0, h1, h2, h3, h4, h5, h6, h7].forEach((val, idx) => odv.setUint32(idx * 4, val, false));
  return out;
}

export function hmacSha256Bytes(keyStr: string, msgStr: string): Uint8Array {
  let key = utf8Bytes(keyStr);
  if (key.length > 64) key = sha256Bytes(key);
  const block = new Uint8Array(64);
  block.set(key);
  const ipad = new Uint8Array(64);
  const opad = new Uint8Array(64);
  for (let i = 0; i < 64; i++) {
    ipad[i] = block[i] ^ 0x36;
    opad[i] = block[i] ^ 0x5c;
  }
  const msg = utf8Bytes(msgStr);
  const inner = new Uint8Array(64 + msg.length);
  inner.set(ipad);
  inner.set(msg, 64);
  const innerHash = sha256Bytes(inner);
  const outer = new Uint8Array(96);
  outer.set(opad);
  outer.set(innerHash, 64);
  return sha256Bytes(outer);
}

export function bytesToHex(bytes: Uint8Array): string {
  let out = '';
  for (let i = 0; i < bytes.length; i++) out += bytes[i].toString(16).padStart(2, '0');
  return out;
}

const B64_CHARS = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';

export function bytesToBase64(bytes: Uint8Array): string {
  let out = '';
  for (let i = 0; i < bytes.length; i += 3) {
    const a = bytes[i];
    const b = i + 1 < bytes.length ? bytes[i + 1] : 0;
    const c = i + 2 < bytes.length ? bytes[i + 2] : 0;
    const n = (a << 16) | (b << 8) | c;
    out += B64_CHARS[(n >>> 18) & 63];
    out += B64_CHARS[(n >>> 12) & 63];
    out += i + 1 < bytes.length ? B64_CHARS[(n >>> 6) & 63] : '=';
    out += i + 2 < bytes.length ? B64_CHARS[n & 63] : '=';
  }
  return out;
}

export function base64ToString(b64: string): string {
  const clean = b64.replace(/-/g, '+').replace(/_/g, '/').replace(/\s+/g, '');
  const pad = clean.length % 4 === 0 ? '' : '='.repeat(4 - (clean.length % 4));
  const full = clean + pad;
  const bytes: number[] = [];
  for (let i = 0; i < full.length; i += 4) {
    const c1 = B64_CHARS.indexOf(full[i]);
    const c2 = B64_CHARS.indexOf(full[i + 1]);
    const c3 = full[i + 2] === '=' ? -1 : B64_CHARS.indexOf(full[i + 2]);
    const c4 = full[i + 3] === '=' ? -1 : B64_CHARS.indexOf(full[i + 3]);
    if (c1 < 0 || c2 < 0) break;
    bytes.push((c1 << 2) | (c2 >> 4));
    if (c3 >= 0) bytes.push(((c2 & 15) << 4) | (c3 >> 2));
    if (c4 >= 0) bytes.push(((c3 & 3) << 6) | c4);
  }
  if (typeof TextDecoder !== 'undefined') return new TextDecoder().decode(new Uint8Array(bytes));
  return String.fromCharCode(...bytes);
}

function base64UrlEncode(bytes: Uint8Array): string {
  return bytesToBase64(bytes).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/g, '');
}

export function hmacSha256Encoded(secret: string, body: string, encoding: string): string {
  const digest = hmacSha256Bytes(secret, body);
  return encoding.toLowerCase() === 'base64' ? bytesToBase64(digest) : bytesToHex(digest);
}

function constantTimeEq(a: string, b: string): boolean {
  if (a.length !== b.length) return false;
  let diff = 0;
  for (let i = 0; i < a.length; i++) diff |= a.charCodeAt(i) ^ b.charCodeAt(i);
  return diff === 0;
}

function verifyPassword(supplied: string, configured: string): boolean {
  if (configured.startsWith('sha256:')) {
    const expected = configured.slice('sha256:'.length).trim().toLowerCase();
    const actual = bytesToHex(sha256Bytes(utf8Bytes(supplied)));
    return constantTimeEq(actual, expected);
  }
  return constantTimeEq(supplied, configured);
}

// ---------------------------------------------------------------------------
// Parsing helpers
// ---------------------------------------------------------------------------

export function parseStringList(raw: unknown): string[] {
  if (raw == null) return [];
  if (Array.isArray(raw)) {
    return raw.map(v => String(v).trim()).filter(Boolean);
  }
  const s = String(raw).trim();
  if (!s) return [];
  if (s.startsWith('[') && s.endsWith(']')) {
    try {
      const parsed = JSON.parse(s);
      if (Array.isArray(parsed)) return parsed.map(v => String(v).trim()).filter(Boolean);
    } catch {
      // Unquoted list: [JWTAuth, PartnerKey]
    }
    return s.slice(1, -1).split(',').map(v => v.trim().replace(/^["']|["']$/g, '')).filter(Boolean);
  }
  return s.split(',').map(v => v.trim().replace(/^["']|["']$/g, '')).filter(Boolean);
}

function headerLookup(headers: Record<string, string> | undefined, name: string): string | null {
  if (!headers) return null;
  const target = name.toLowerCase();
  for (const [k, v] of Object.entries(headers)) {
    if (k.toLowerCase() === target) return v;
  }
  return null;
}

function queryLookup(path: string, name: string): string | null {
  const qIdx = path.indexOf('?');
  if (qIdx < 0) return null;
  const qs = path.slice(qIdx + 1);
  for (const pair of qs.split('&')) {
    const eq = pair.indexOf('=');
    const k = eq >= 0 ? decodeURIComponent(pair.slice(0, eq)) : decodeURIComponent(pair);
    if (k === name) return eq >= 0 ? decodeURIComponent(pair.slice(eq + 1)) : '';
  }
  return null;
}

function strVal(v: unknown, fallback = ''): string {
  if (v == null) return fallback;
  return String(v).trim().replace(/^["']|["']$/g, '');
}

function numVal(v: unknown, fallback: number): number {
  const n = Number(v);
  return Number.isFinite(n) ? n : fallback;
}

// ---------------------------------------------------------------------------
// JWT signing & verification (HS256)
// ---------------------------------------------------------------------------

export function signHs256Jwt(payload: Record<string, unknown>, secret: string): string {
  const header = base64UrlEncode(utf8Bytes(JSON.stringify({ alg: 'HS256', typ: 'JWT' })));
  const body = base64UrlEncode(utf8Bytes(JSON.stringify(payload)));
  const sig = base64UrlEncode(hmacSha256Bytes(secret, `${header}.${body}`));
  return `${header}.${body}.${sig}`;
}

function verifyJwtToken(scheme: AuthSchemeSection, token: string): AuthContext | null {
  const parts = token.split('.');
  if (parts.length !== 3) return null;
  const [hdrB64, payB64, sigB64] = parts;
  const secret = strVal(scheme.kv.secret);
  if (secret) {
    const expectedSig = base64UrlEncode(hmacSha256Bytes(secret, `${hdrB64}.${payB64}`));
    if (!constantTimeEq(sigB64, expectedSig)) return null;
  }
  let claims: Record<string, unknown>;
  try {
    claims = JSON.parse(base64ToString(payB64));
  } catch {
    return null;
  }
  const nowSec = Math.floor(Date.now() / 1000);
  const leeway = numVal(scheme.kv.leeway, 60);
  if (typeof claims.exp === 'number' && nowSec > claims.exp + leeway) return null;
  const iss = strVal(scheme.kv.issuer);
  if (iss && claims.iss !== iss) return null;
  const aud = strVal(scheme.kv.audience);
  if (aud) {
    const okAud = Array.isArray(claims.aud) ? claims.aud.includes(aud) : claims.aud === aud;
    if (!okAud) return null;
  }
  const rolesClaim = strVal(scheme.kv.roles_claim, 'roles');
  const scopesClaim = strVal(scheme.kv.scopes_claim, 'scope');
  const rawRoles = claims[rolesClaim];
  const rawScopes = claims[scopesClaim] ?? claims.scopes;
  const roles = Array.isArray(rawRoles) ? rawRoles.map(String) : parseStringList(rawRoles);
  const scopes = Array.isArray(rawScopes)
    ? rawScopes.map(String)
    : typeof rawScopes === 'string'
      ? rawScopes.split(/[\s,]+/).map(s => s.trim()).filter(Boolean)
      : [];
  return {
    authenticated: true,
    scheme: scheme.name,
    type: 'jwt',
    sub: String(claims.sub ?? ''),
    roles,
    scopes,
    claims,
  };
}

// ---------------------------------------------------------------------------
// Token endpoint handler (POST /auth/token for JWT schemes)
// ---------------------------------------------------------------------------

export function tryHandleTokenEndpoint(
  authSchemes: Record<string, AuthSchemeSection>,
  req: MockRequest,
): MockResponse | null {
  if (req.method.toUpperCase() !== 'POST') return null;
  const cleanPath = req.path.split('?')[0].replace(/\/$/, '') || '/';
  for (const scheme of Object.values(authSchemes)) {
    if (scheme.type !== 'jwt') continue;
    const ep = strVal(scheme.kv.token_endpoint).replace(/\/$/, '');
    if (!ep || ep !== cleanPath) continue;

    let username = '';
    let password = '';
    const authHdr = headerLookup(req.headers, 'authorization');
    if (authHdr && authHdr.toLowerCase().startsWith('basic ')) {
      const decoded = base64ToString(authHdr.slice(6).trim());
      const colon = decoded.indexOf(':');
      if (colon >= 0) {
        username = decoded.slice(0, colon);
        password = decoded.slice(colon + 1);
      }
    } else if (req.body) {
      try {
        const parsed = JSON.parse(req.body);
        username = String(parsed.username ?? '');
        password = String(parsed.password ?? '');
      } catch {
        // ignore
      }
    }

    const users = scheme.users.slice();
    if (users.length === 0 && scheme.kv.username) {
      users.push({
        username: strVal(scheme.kv.username),
        password: strVal(scheme.kv.password),
        roles: parseStringList(scheme.kv.roles),
        scopes: parseStringList(scheme.kv.scopes),
      });
    }

    const matched = users.find(
      u => strVal(u.username) === username && verifyPassword(password, strVal(u.password)),
    );
    if (!matched) {
      return {
        status: 401,
        headers: {
          'Content-Type': 'application/json',
          'WWW-Authenticate': `Basic realm="${scheme.name}"`,
        },
        body: { error: 'Invalid credentials' },
        auth: anonymousAuth(),
        logs: [],
      };
    }

    const expSec = numVal(scheme.kv.expiration ?? scheme.kv.token_expiry, 3600);
    const nowSec = Math.floor(Date.now() / 1000);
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
    const iss = strVal(scheme.kv.issuer);
    const aud = strVal(scheme.kv.audience);
    if (iss) payload.iss = iss;
    if (aud) payload.aud = aud;

    const secret = strVal(scheme.kv.secret, 'vectrune-emulator-secret');
    const token = signHs256Jwt(payload, secret);
    return {
      status: 200,
      headers: { 'Content-Type': 'application/json' },
      body: { token, token_type: 'Bearer', expires_in: expSec, sub: username, roles, scopes },
      auth: {
        authenticated: true,
        scheme: scheme.name,
        type: 'jwt',
        sub: username,
        roles,
        scopes,
        claims: payload,
      },
      logs: [],
    };
  }
  return null;
}

// ---------------------------------------------------------------------------
// Per-scheme request authentication
// ---------------------------------------------------------------------------

function authenticateWithScheme(
  scheme: AuthSchemeSection,
  req: MockRequest,
): AuthContext | null {
  const stype = scheme.type.toLowerCase().replace('-', '_');

  if (stype === 'jwt') {
    const hdr = headerLookup(req.headers, 'authorization');
    if (!hdr || !hdr.toLowerCase().startsWith('bearer ')) return null;
    return verifyJwtToken(scheme, hdr.slice(7).trim());
  }

  if (stype === 'oauth2' || stype === 'oauth' || stype === 'oidc') {
    const hdr = headerLookup(req.headers, 'authorization');
    if (!hdr || !hdr.toLowerCase().startsWith('bearer ')) return null;
    const tok = hdr.slice(7).trim();
    const matched = scheme.tokens.find(t => constantTimeEq(tok, strVal(t.token)));
    if (matched) {
      const sub = strVal(matched.sub, 'oauth2-client');
      const roles = parseStringList(matched.roles);
      const scopes = parseStringList(matched.scopes);
      return {
        authenticated: true,
        scheme: scheme.name,
        type: 'oauth2',
        sub,
        roles,
        scopes,
        claims: { active: true, sub },
      };
    }
    if (strVal(scheme.kv.secret)) {
      const jwtRes = verifyJwtToken(scheme, tok);
      if (jwtRes) return { ...jwtRes, type: 'oauth2' };
    }
    return null;
  }

  if (stype === 'api_key' || stype === 'apikey') {
    const hdrName = strVal(scheme.kv.header, 'X-API-Key');
    const queryName = strVal(scheme.kv.query);
    const supplied = headerLookup(req.headers, hdrName) ?? (queryName ? queryLookup(req.path, queryName) : null);
    if (!supplied) return null;
    const keys = scheme.keys.slice();
    if (keys.length === 0 && scheme.kv.key) {
      keys.push({
        key: strVal(scheme.kv.key),
        sub: strVal(scheme.kv.sub, 'api-key'),
        roles: parseStringList(scheme.kv.roles),
        scopes: parseStringList(scheme.kv.scopes),
      });
    }
    const matched = keys.find(k => constantTimeEq(supplied, strVal(k.key)));
    if (!matched) return null;
    return {
      authenticated: true,
      scheme: scheme.name,
      type: 'api_key',
      sub: strVal(matched.sub, 'api-key'),
      roles: parseStringList(matched.roles),
      scopes: parseStringList(matched.scopes),
      claims: { header: hdrName },
    };
  }

  if (stype === 'basic') {
    const hdr = headerLookup(req.headers, 'authorization');
    if (!hdr || !hdr.toLowerCase().startsWith('basic ')) return null;
    const decoded = base64ToString(hdr.slice(6).trim());
    const colon = decoded.indexOf(':');
    if (colon < 0) return null;
    const user = decoded.slice(0, colon);
    const pass = decoded.slice(colon + 1);
    const users = scheme.users.slice();
    if (users.length === 0 && scheme.kv.username) {
      users.push({
        username: strVal(scheme.kv.username),
        password: strVal(scheme.kv.password),
        roles: parseStringList(scheme.kv.roles),
        scopes: parseStringList(scheme.kv.scopes),
      });
    }
    const matched = users.find(
      u => strVal(u.username) === user && verifyPassword(pass, strVal(u.password)),
    );
    if (!matched) return null;
    return {
      authenticated: true,
      scheme: scheme.name,
      type: 'basic',
      sub: user,
      roles: parseStringList(matched.roles),
      scopes: parseStringList(matched.scopes),
      claims: { username: user },
    };
  }

  if (stype === 'bearer') {
    const hdr = headerLookup(req.headers, 'authorization');
    if (!hdr || !hdr.toLowerCase().startsWith('bearer ')) return null;
    const tok = hdr.slice(7).trim();
    const tokens = scheme.tokens.slice();
    if (tokens.length === 0 && scheme.kv.token) {
      tokens.push({
        token: strVal(scheme.kv.token),
        sub: strVal(scheme.kv.sub, 'bearer-client'),
        roles: parseStringList(scheme.kv.roles),
        scopes: parseStringList(scheme.kv.scopes),
      });
    }
    const matched = tokens.find(t => constantTimeEq(tok, strVal(t.token)));
    if (!matched) return null;
    const sub = strVal(matched.sub, 'bearer-client');
    return {
      authenticated: true,
      scheme: scheme.name,
      type: 'bearer',
      sub,
      roles: parseStringList(matched.roles),
      scopes: parseStringList(matched.scopes),
      claims: { sub },
    };
  }

  if (stype === 'hmac' || stype === 'webhook') {
    const hdrName = strVal(scheme.kv.header, 'X-Webhook-Signature');
    const supplied = headerLookup(req.headers, hdrName);
    if (!supplied) return null;
    const secret = strVal(scheme.kv.secret);
    if (!secret) return null;
    const prefix = strVal(scheme.kv.prefix);
    const encoding = strVal(scheme.kv.encoding, 'hex');
    const sigVal = prefix && supplied.startsWith(prefix) ? supplied.slice(prefix.length) : supplied;
    const expected = hmacSha256Encoded(secret, req.body ?? '', encoding);
    if (!constantTimeEq(sigVal.toLowerCase(), expected.toLowerCase()) && !constantTimeEq(sigVal, expected)) {
      return null;
    }
    const sub = strVal(scheme.kv.sub, 'webhook-sender');
    return {
      authenticated: true,
      scheme: scheme.name,
      type: 'hmac',
      sub,
      roles: parseStringList(scheme.kv.roles),
      scopes: parseStringList(scheme.kv.scopes),
      claims: { verified: true, encoding },
    };
  }

  if (stype === 'cookie' || stype === 'session') {
    const cookieName = strVal(scheme.kv.cookie_name, 'vectrune_session');
    const cookieHdr = headerLookup(req.headers, 'cookie');
    if (!cookieHdr) return null;
    let cookieVal: string | null = null;
    for (const part of cookieHdr.split(';')) {
      const eq = part.indexOf('=');
      if (eq < 0) continue;
      if (part.slice(0, eq).trim() === cookieName) {
        cookieVal = part.slice(eq + 1).trim();
        break;
      }
    }
    if (!cookieVal) return null;
    const matched = scheme.tokens.find(t => constantTimeEq(cookieVal!, strVal(t.token)));
    if (matched) {
      const sub = strVal(matched.sub, 'session-user');
      return {
        authenticated: true,
        scheme: scheme.name,
        type: 'cookie',
        sub,
        roles: parseStringList(matched.roles),
        scopes: parseStringList(matched.scopes),
        claims: { cookie: cookieName },
      };
    }
    const secret = strVal(scheme.kv.secret);
    if (secret && cookieVal.includes('.')) {
      const dot = cookieVal.lastIndexOf('.');
      const payloadB64 = cookieVal.slice(0, dot);
      const sig = cookieVal.slice(dot + 1);
      const expected = base64UrlEncode(hmacSha256Bytes(secret, payloadB64));
      if (constantTimeEq(sig, expected)) {
        try {
          const payload = JSON.parse(base64ToString(payloadB64));
          return {
            authenticated: true,
            scheme: scheme.name,
            type: 'cookie',
            sub: String(payload.sub ?? 'session-user'),
            roles: parseStringList(payload.roles),
            scopes: parseStringList(payload.scopes),
            claims: payload,
          };
        } catch {
          return null;
        }
      }
    }
    return null;
  }

  return null;
}

// ---------------------------------------------------------------------------
// Policy Resolution + Enforcement + Rate Limiting + CORS
// ---------------------------------------------------------------------------

export function resolveRouteAuthNames(route: RouteSection, app: AppSection | null): string[] {
  if (route.meta.auth !== undefined) {
    const list = parseStringList(route.meta.auth);
    if (list.length === 1 && list[0].toLowerCase() === 'none') return [];
    return list;
  }
  if (app && app.default_auth !== undefined) {
    const list = parseStringList(app.default_auth);
    if (list.length === 1 && list[0].toLowerCase() === 'none') return [];
    return list;
  }
  return [];
}

export interface RateLimitPolicy {
  requests: number;
  window: number;
  key: string;
}

function parseRateLimit(raw: unknown): RateLimitPolicy | null | 'none' {
  if (raw == null) return null;
  if (raw === false) return 'none';
  if (typeof raw === 'string') {
    const t = raw.trim();
    if (!t || t.toLowerCase() === 'none' || t.toLowerCase() === 'false') return 'none';
    try {
      const parsed = JSON.parse(t);
      return parseRateLimit(parsed);
    } catch {
      return null;
    }
  }
  if (typeof raw === 'object') {
    const obj = raw as Record<string, unknown>;
    return {
      requests: Math.max(1, Math.round(numVal(obj.requests, 60))),
      window: Math.max(1, Math.round(numVal(obj.window, 60))),
      key: strVal(obj.key, 'ip'),
    };
  }
  return null;
}

export function resolveRateLimitPolicy(route: RouteSection, app: AppSection | null): RateLimitPolicy | null {
  if (route.meta.rate_limit !== undefined) {
    const parsed = parseRateLimit(route.meta.rate_limit);
    return parsed === 'none' ? null : parsed;
  }
  if (app && app.rate_limit !== undefined) {
    const parsed = parseRateLimit(app.rate_limit);
    return parsed === 'none' ? null : parsed;
  }
  return null;
}

export class EmulatorRateLimiter {
  private buckets = new Map<string, { count: number; windowStart: number }>();

  reset(): void {
    this.buckets.clear();
  }

  check(
    routeKey: string,
    policy: RateLimitPolicy,
    req: MockRequest,
    auth: AuthContext,
  ): { allowed: boolean; headers: Record<string, string> } {
    const now = Date.now();
    const winMs = policy.window * 1000;
    let subjectKey = req.clientIp ?? '127.0.0.1';
    if (policy.key === 'global') subjectKey = 'global';
    else if (policy.key === 'auth') subjectKey = auth.authenticated && auth.sub ? auth.sub : subjectKey;
    else if (policy.key.startsWith('header:')) {
      const hdr = policy.key.slice('header:'.length).trim();
      subjectKey = headerLookup(req.headers, hdr) ?? subjectKey;
    }

    const bucketId = `${routeKey}::${subjectKey}`;
    let entry = this.buckets.get(bucketId);
    if (!entry || now - entry.windowStart >= winMs) {
      entry = { count: 0, windowStart: now };
      this.buckets.set(bucketId, entry);
    }
    entry.count += 1;
    const remaining = Math.max(0, policy.requests - entry.count);
    const headers: Record<string, string> = {
      'X-RateLimit-Limit': String(policy.requests),
      'X-RateLimit-Remaining': String(remaining),
      'X-RateLimit-Window': String(policy.window),
    };
    if (entry.count > policy.requests) {
      const retryAfter = Math.max(1, Math.ceil((entry.windowStart + winMs - now) / 1000));
      headers['Retry-After'] = String(retryAfter);
      return { allowed: false, headers };
    }
    return { allowed: true, headers };
  }
}

export function buildCorsHeaders(app: AppSection | null, req: MockRequest): Record<string, string> {
  if (!app || app.cors === undefined || app.cors === false) return {};
  const raw = app.cors;
  if (raw === true || raw === '*' || raw === 'true') {
    return { 'Access-Control-Allow-Origin': '*' };
  }
  const origins = parseStringList(raw);
  if (origins.length === 0) return {};
  const reqOrigin = headerLookup(req.headers, 'origin');
  const chosen = reqOrigin && origins.includes(reqOrigin) ? reqOrigin : origins[0];
  return { 'Access-Control-Allow-Origin': chosen };
}

export function enforceRouteAuth(
  route: RouteSection,
  app: AppSection | null,
  authSchemes: Record<string, AuthSchemeSection>,
  req: MockRequest,
): { ok: true; auth: AuthContext } | { ok: false; response: MockResponse } {
  const allowedNames = resolveRouteAuthNames(route, app);
  if (allowedNames.length === 0) {
    return { ok: true, auth: anonymousAuth() };
  }

  let resolved: AuthContext | null = null;
  let challenge = `Bearer realm="${app?.name || 'Vectrune API'}"`;
  for (const name of allowedNames) {
    const scheme = authSchemes[name];
    if (!scheme) continue;
    if (scheme.type.toLowerCase() === 'basic') {
      challenge = `Basic realm="${strVal(scheme.kv.realm, 'Vectrune API')}"`;
    }
    const ctx = authenticateWithScheme(scheme, req);
    if (ctx) {
      resolved = ctx;
      break;
    }
  }

  if (!resolved) {
    return {
      ok: false,
      response: {
        status: 401,
        headers: {
          'Content-Type': 'application/json',
          'WWW-Authenticate': challenge,
        },
        body: { error: 'Unauthorized', schemes: allowedNames },
        auth: anonymousAuth(),
        logs: [],
      },
    };
  }

  const reqRoles = parseStringList(route.meta.roles);
  if (reqRoles.length > 0 && !reqRoles.some(r => resolved!.roles.includes(r))) {
    return {
      ok: false,
      response: {
        status: 403,
        headers: { 'Content-Type': 'application/json' },
        body: { error: 'Forbidden', required_roles: reqRoles, caller_roles: resolved.roles },
        auth: resolved,
        logs: [],
      },
    };
  }

  const reqScopes = parseStringList(route.meta.scopes);
  if (reqScopes.length > 0) {
    const missing = reqScopes.filter(s => !resolved!.scopes.includes(s));
    if (missing.length > 0) {
      return {
        ok: false,
        response: {
          status: 403,
          headers: { 'Content-Type': 'application/json' },
          body: { error: 'Forbidden', missing_scopes: missing, caller_scopes: resolved.scopes },
          auth: resolved,
          logs: [],
        },
      };
    }
  }

  return { ok: true, auth: resolved };
}
