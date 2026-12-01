import { describe, it, expect } from 'vitest';
import { parse, createRestApp as createApp, hmacSha256Encoded, bytesToBase64 } from '../src/rest';

const COMPREHENSIVE_API = `#!RUNE
@App
name = EmulatorAuthAPI
version = 1.0.0
type = REST
cors = ["https://app.example.com"]
default_auth = JWTAuth
rate_limit = {"requests": 50, "window": 60, "key": "ip"}

@Authentication/JWTAuth
type = jwt
algorithm = HS256
secret = "emu-jwt-secret"
issuer = "emu.vectrune.dev"
audience = "emu-api"
token_endpoint = "/auth/token"
users:
    {"username":"alice","password":"alice-pass","roles":["admin"],"scopes":["orders:read","orders:write","admin:audit"]}
    {"username":"bob","password":"bob-pass","roles":["viewer"],"scopes":["orders:read"]}

@Authentication/OAuth2IdP
type = oauth2
tokens:
    {"token":"oauth_tok_1","sub":"checkout-svc","roles":["service"],"scopes":["orders:read","orders:write"]}

@Authentication/PartnerKey
type = api_key
header = "X-API-Key"
keys:
    {"key":"pk_live_77","sub":"partner-acme","roles":["partner"],"scopes":["orders:read"]}

@Authentication/StaffBasic
type = basic
realm = "Ops"
users:
    {"username":"ops","password":"ops-secret","roles":["ops"],"scopes":["ops:read"]}

@Authentication/SvcBearer
type = bearer
tokens:
    {"token":"svc_tok_99","sub":"worker","roles":["service"],"scopes":["jobs:run"]}

@Authentication/WebhookSig
type = hmac
header = "X-Webhook-Signature"
secret = "whsec_demo"
prefix = "sha256="
encoding = hex
sub = "stripe-hook"
scopes = ["webhooks:ingest"]

@Authentication/WebCookie
type = cookie
cookie_name = "emu_sess"
tokens:
    {"token":"sess_alice","sub":"alice-web","roles":["member"],"scopes":["orders:read"]}

@Route/GET/health
auth = none
rate_limit = none
run:
    respond 200 "OK"

@Route/GET/orders
auth = [JWTAuth, OAuth2IdP, PartnerKey, WebCookie]
scopes = ["orders:read"]
run:
    return {"caller": auth.sub, "scheme": auth.scheme, "roles": auth.roles}

@Route/PATCH/orders/{id}
roles = ["admin"]
scopes = ["orders:write"]
run:
    return {"updated": id, "actor": auth.sub, "patch": body}

@Route/GET/ops
auth = StaffBasic
run:
    return {"ops": auth.sub}

@Route/POST/jobs
auth = SvcBearer
scopes = ["jobs:run"]
run:
    return {"worker": auth.sub}

@Route/POST/webhooks
auth = WebhookSig
scopes = ["webhooks:ingest"]
run:
    return {"sender": auth.sub, "payload": body}

@Route/GET/admin/audit
roles = ["admin"]
scopes = ["admin:audit"]
rate_limit = {"requests": 2, "window": 60, "key": "auth"}
run:
    return {"auditor": auth.sub}
`;

describe('rune-emulator REST auth, RBAC, scopes, and rate limits', () => {
  it('enforces all 7 auth schemes, RBAC/scopes, PATCH, auth.* context, and rate limiting', () => {
    const doc = parse(COMPREHENSIVE_API);
    const app = createApp(doc);

    // Public route with respond 200 "OK"
    const health = app.request({ method: 'GET', path: '/health' });
    expect(health.status).toBe(200);
    expect(health.body).toBe('OK');
    expect(health.headers?.['Content-Type']).toContain('text/plain');
    expect(health.headers?.['Access-Control-Allow-Origin']).toBe('https://app.example.com');

    // Unauthenticated protected route -> 401
    expect(app.request({ method: 'GET', path: '/orders' }).status).toBe(401);

    // 1. JWT via token_endpoint (alice & bob)
    const aliceTokRes = app.request({
      method: 'POST',
      path: '/auth/token',
      body: JSON.stringify({ username: 'alice', password: 'alice-pass' }),
    });
    expect(aliceTokRes.status).toBe(200);
    const aliceToken = (aliceTokRes.body as { token: string }).token;

    const bobTokRes = app.request({
      method: 'POST',
      path: '/auth/token',
      body: JSON.stringify({ username: 'bob', password: 'bob-pass' }),
    });
    const bobToken = (bobTokRes.body as { token: string }).token;

    const ordersJwt = app.request({
      method: 'GET',
      path: '/orders',
      headers: { Authorization: `Bearer ${aliceToken}` },
    });
    expect(ordersJwt.status).toBe(200);
    expect(ordersJwt.body).toEqual({ caller: 'alice', scheme: 'JWTAuth', roles: ['admin'] });

    // 2. OAuth2 OR fallback
    const ordersOauth = app.request({
      method: 'GET',
      path: '/orders',
      headers: { Authorization: 'Bearer oauth_tok_1' },
    });
    expect(ordersOauth.status).toBe(200);
    expect((ordersOauth.body as { caller: string }).caller).toBe('checkout-svc');

    // 3. API Key OR fallback
    const ordersKey = app.request({
      method: 'GET',
      path: '/orders',
      headers: { 'X-API-Key': 'pk_live_77' },
    });
    expect(ordersKey.status).toBe(200);
    expect((ordersKey.body as { caller: string }).caller).toBe('partner-acme');

    // 4. Cookie OR fallback
    const ordersCookie = app.request({
      method: 'GET',
      path: '/orders',
      headers: { Cookie: 'emu_sess=sess_alice' },
    });
    expect(ordersCookie.status).toBe(200);
    expect((ordersCookie.body as { caller: string }).caller).toBe('alice-web');

    // 5. Basic Auth
    const basicCreds = bytesToBase64(new TextEncoder().encode('ops:ops-secret'));
    const opsRes = app.request({
      method: 'GET',
      path: '/ops',
      headers: { Authorization: `Basic ${basicCreds}` },
    });
    expect(opsRes.status).toBe(200);
    expect(opsRes.body).toEqual({ ops: 'ops' });

    // 6. Opaque Bearer
    const jobsRes = app.request({
      method: 'POST',
      path: '/jobs',
      headers: { Authorization: 'Bearer svc_tok_99' },
    });
    expect(jobsRes.status).toBe(200);
    expect(jobsRes.body).toEqual({ worker: 'worker' });

    // 7. HMAC-SHA256 Webhook
    const hookBody = '{"event":"paid"}';
    const goodSig = 'sha256=' + hmacSha256Encoded('whsec_demo', hookBody, 'hex');
    expect(
      app.request({
        method: 'POST',
        path: '/webhooks',
        body: hookBody,
        headers: { 'X-Webhook-Signature': 'sha256=deadbeef' },
      }).status,
    ).toBe(401);
    const hookOk = app.request({
      method: 'POST',
      path: '/webhooks',
      body: hookBody,
      headers: { 'X-Webhook-Signature': goodSig },
    });
    expect(hookOk.status).toBe(200);
    expect((hookOk.body as { sender: string }).sender).toBe('stripe-hook');

    // PATCH + RBAC 403 for bob vs 200 for alice
    const bobPatch = app.request({
      method: 'PATCH',
      path: '/orders/ord-42',
      body: '{"status":"shipped"}',
      headers: { Authorization: `Bearer ${bobToken}` },
    });
    expect(bobPatch.status).toBe(403);

    const alicePatch = app.request({
      method: 'PATCH',
      path: '/orders/ord-42',
      body: '{"status":"shipped"}',
      headers: { Authorization: `Bearer ${aliceToken}` },
    });
    expect(alicePatch.status).toBe(200);
    expect(alicePatch.body).toEqual({
      updated: 'ord-42',
      actor: 'alice',
      patch: { status: 'shipped' },
    });

    // Rate limiting: 2 req/60s -> 3rd returns 429 + Retry-After, then reset works
    const a1 = app.request({ method: 'GET', path: '/admin/audit', headers: { Authorization: `Bearer ${aliceToken}` } });
    const a2 = app.request({ method: 'GET', path: '/admin/audit', headers: { Authorization: `Bearer ${aliceToken}` } });
    const a3 = app.request({ method: 'GET', path: '/admin/audit', headers: { Authorization: `Bearer ${aliceToken}` } });
    expect(a1.status).toBe(200);
    expect(a1.headers?.['X-RateLimit-Remaining']).toBe('1');
    expect(a2.status).toBe(200);
    expect(a2.headers?.['X-RateLimit-Remaining']).toBe('0');
    expect(a3.status).toBe(429);
    expect(a3.headers?.['Retry-After']).toBeDefined();

    app.resetRateLimits();
    const a4 = app.request({ method: 'GET', path: '/admin/audit', headers: { Authorization: `Bearer ${aliceToken}` } });
    expect(a4.status).toBe(200);
  });

  it('executes GraphQL queries and mutations with JWT auth, per-resolver roles/scopes, and rate limiting', () => {
    const gqlSource = `#!RUNE
@App
name = BookGraphQL
type = GraphQL
cors = true
default_auth = JWTAuth
rate_limit = {"requests": 3, "window": 60, "key": "auth"}

@Authentication/JWTAuth
type = jwt
algorithm = HS256
secret = "gql-secret"
token_endpoint = "/auth/token"
users:
    {"username":"alice","password":"alice-pass","roles":["admin"],"scopes":["books:read","books:write"]}
    {"username":"bob","password":"bob-pass","roles":["viewer"],"scopes":["books:read"]}

@Schema/Book
id = number
title = string
owner = string

@GraphQL/Query
books:
    books = memory.get "books"
    return books

@GraphQL/Mutation/Book
roles = ["admin"]
scopes = ["books:write"]
addBook(title: string):
    books = memory.get "books"
    new_book = { id: 99, title: title, owner: auth.sub }
    memory.append "books" new_book
    return new_book

@Memory/books
+ id = 1
  title = "The Rust Book"
  owner = "alice"
`;
    const doc = parse(gqlSource);
    const app = createApp(doc);

    // Unauthenticated -> 401
    expect(
      app.request({
        method: 'POST',
        path: '/graphql',
        body: JSON.stringify({ query: '{ books { id title } }' }),
      }).status,
    ).toBe(401);

    const aliceToken = (
      app.request({
        method: 'POST',
        path: '/auth/token',
        body: JSON.stringify({ username: 'alice', password: 'alice-pass' }),
      }).body as { token: string }
    ).token;

    const bobToken = (
      app.request({
        method: 'POST',
        path: '/auth/token',
        body: JSON.stringify({ username: 'bob', password: 'bob-pass' }),
      }).body as { token: string }
    ).token;

    // Query with bob -> 200 + projected fields
    const qRes = app.request({
      method: 'POST',
      path: '/graphql',
      headers: { Authorization: `Bearer ${bobToken}` },
      body: JSON.stringify({ query: 'query { books { id title } }' }),
    });
    expect(qRes.status).toBe(200);
    expect(qRes.body).toEqual({ data: { books: [{ id: 1, title: 'The Rust Book' }] } });

    // Mutation with bob -> GraphQL Forbidden error
    const mForbid = app.request({
      method: 'POST',
      path: '/graphql',
      headers: { Authorization: `Bearer ${bobToken}` },
      body: JSON.stringify({
        query: 'mutation Add($title: String!) { addBook(title: $title) { id title owner } }',
        variables: { title: 'Blocked' },
      }),
    });
    expect(mForbid.status).toBe(200);
    expect((mForbid.body as { errors?: Array<{ message: string }> }).errors?.[0].message).toContain('Forbidden');

    // Mutation with alice -> persists to memory & injects auth.sub
    const mOk = app.request({
      method: 'POST',
      path: '/graphql',
      headers: { Authorization: `Bearer ${aliceToken}` },
      body: JSON.stringify({
        query: 'mutation Add($title: String!) { addBook(title: $title) { id title owner } }',
        variables: { title: 'Vectrune Guide' },
      }),
    });
    expect(mOk.status).toBe(200);
    expect(mOk.body).toEqual({ data: { addBook: { id: 99, title: 'Vectrune Guide', owner: 'alice' } } });

    // Re-query books with alice -> sees newly added book!
    const qAfter = app.request({
      method: 'POST',
      path: '/graphql',
      headers: { Authorization: `Bearer ${aliceToken}` },
      body: JSON.stringify({ query: '{ books { id title owner } }' }),
    });
    expect((qAfter.body as { data: { books: unknown[] } }).data.books.length).toBe(2);

    // Rate limit (3 req/60s for alice: 2 used, 3rd ok, 4th -> 429)
    expect(
      app.request({
        method: 'POST',
        path: '/graphql',
        headers: { Authorization: `Bearer ${aliceToken}` },
        body: JSON.stringify({ query: '{ health }' }),
      }).status,
    ).toBe(200);
    expect(
      app.request({
        method: 'POST',
        path: '/graphql',
        headers: { Authorization: `Bearer ${aliceToken}` },
        body: JSON.stringify({ query: '{ health }' }),
      }).status,
    ).toBe(429);
  });
});
