# Proposal: Declarative TLS & Mutual TLS (mTLS) for Vectrune

**Status:** Draft for Review  
**Scope:** Native Rust server runtime (`REST`, `GraphQL`, `STATIC`, `RUNE-DB`, `VECT-EVENT`, `Rune-Web` hosts) + CLI + Rune API Studio  
**Related:** Comprehensive REST Authentication & Rate Limiting (`src/apps/rest/auth.rs`)

---

## 1. Motivation

Vectrune now supports 7 declarative application-layer authentication schemes (`jwt`, `oauth2`, `api_key`, `basic`, `bearer`, `hmac`, `cookie`), RBAC/scope enforcement, CORS, and fixed-window rate limiting. However, all server listeners currently bind plaintext HTTP (`TcpListener::bind`).

Production APIs and zero-trust service-to-service deployments need first-class transport security:

1. **Direct TLS termination** for single-binary deployments without requiring Nginx/Caddy in front.
2. **Automatic ACME (Let's Encrypt) certificates** for zero-ops public HTTPS services.
3. **Mutual TLS (mTLS)** for service-to-service and high-security partner APIs, integrated directly into `@Authentication` and the injected `auth.*` request context.
4. **Reverse-proxy awareness** when Vectrune runs behind Envoy, NGINX, Cloudflare, or AWS ALB and trusts forwarded client certificate headers.

---

## 2. Proposed Rune Syntax

### 2.1 Manual Certificates & Hot Reload (`@TLS`)

```rune
@TLS/ProductionTLS
mode = manual                    # manual | acme | self_signed | proxy
cert = env("TLS_CERT_PATH")      # PEM certificate chain file (or inline PEM)
key = env("TLS_KEY_PATH")        # PEM private key file
min_version = "1.3"              # "1.2" (default) | "1.3"
alpn = ["h2", "http/1.1"]
reload_interval = 300            # Optional seconds to watch/reload rotated certs (0 = off)
redirect_http = 80               # Optional HTTP -> HTTPS 308 redirect listener
hsts = { "max_age": 31536000, "include_subdomains": true, "preload": false }

@App
name = OrdersAPI
type = REST
port = 443
tls = ProductionTLS
```

### 2.2 Local Development Self-Signed TLS (`mode = self_signed`)

```rune
@TLS/DevTLS
mode = self_signed
hosts = ["localhost", "127.0.0.1"]
cache_dir = ".vectrune/certs"
```

Generates and caches a local self-signed certificate via `rcgen` on startup so developers can test `https://localhost:8443` and `Secure` cookies without OpenSSL commands.

### 2.3 Automatic ACME / Let's Encrypt (`mode = acme`)

```rune
@TLS/AutoHTTPS
mode = acme
domains = ["api.example.com"]
email = "ops@example.com"
challenge = "tls-alpn-01"        # tls-alpn-01 (default) | http-01
directory = "production"         # production | staging | custom URL
cache_dir = ".vectrune/acme"
redirect_http = 80
hsts = true
```

### 2.4 Mutual TLS (mTLS) Integrated with `@Authentication`

Transport-level client certificate verification is declared on `@TLS`, and identity mapping / route enforcement composes with `@Authentication` just like any other auth scheme:

```rune
@TLS/ServiceMTLS
mode = manual
cert = "/etc/certs/server.pem"
key = "/etc/certs/server-key.pem"
client_ca = "/etc/certs/internal-ca.pem"
client_auth = "optional"         # none (default) | optional | required
# Optional: enforce cert pinning or revocation
crl = "/etc/certs/revoked.crl"   # Phase 2

@Authentication/ServiceCert
type = mtls
# Match subject CN, SAN DNS/URI (including SPIFFE IDs), or SHA-256 fingerprint
allowed_subjects = ["CN=billing-worker", "spiffe://prod.internal/ns/payments/*"]
role_map:
    {"match": "spiffe://prod.internal/ns/payments/*", "roles": ["service", "payments"], "scopes": ["orders:write"]}
    {"match": "CN=ops-cli", "roles": ["admin"], "scopes": ["admin:audit"]}

@Route/POST /internal/settlements
auth = ServiceCert
roles = ["payments"]
run:
    return {"settled_by": auth.sub, "fingerprint": auth.claims.fingerprint_sha256}
```

When `client_auth = "optional"`, public routes (e.g., `/health`) remain reachable over standard TLS while `@Route ... auth = ServiceCert` rejects callers without a verified client certificate (`401`) or with an untrusted subject/SAN (`403`). When `client_auth = "required"`, the TLS handshake itself rejects unauthenticated peers before HTTP parsing.

### 2.5 Reverse-Proxy TLS / mTLS Termination (`mode = proxy`)

When running behind Envoy, NGINX, Cloudflare, or an API Gateway:

```rune
@TLS/BehindEnvoy
mode = proxy
trusted_proxies = ["10.0.0.0/8", "127.0.0.1/32"]
client_cert_header = "X-Forwarded-Client-Cert"   # or X-SSL-Client-Cert
enforce_https_header = "X-Forwarded-Proto"       # rejects non-https if set
```

Only connections originating from `trusted_proxies` are allowed to populate `auth.client_cert` / `X-Forwarded-Proto`, preventing header-spoofing attacks.

---

## 3. Injected `auth` Context for mTLS

When a verified client certificate is presented (either natively via `rustls` or via a trusted proxy), Vectrune populates the same `auth` object available in `run:` steps:

```json
{
  "authenticated": true,
  "scheme": "ServiceCert",
  "type": "mtls",
  "sub": "spiffe://prod.internal/ns/payments/billing",
  "roles": ["service", "payments"],
  "scopes": ["orders:write"],
  "claims": {
    "subject_dn": "CN=billing-worker,O=Vectrune",
    "issuer_dn": "CN=Vectrune Internal CA",
    "san_dns": ["billing.internal"],
    "san_uri": ["spiffe://prod.internal/ns/payments/billing"],
    "serial": "04:9a:...",
    "not_after": "2027-01-01T00:00:00Z",
    "fingerprint_sha256": "e3b0c442..."
  }
}
```

And OpenAPI 3.0 / 3.1 emits `{ "type": "mutualTLS" }` under `components.securitySchemes`.

---

## 4. Implementation Architecture (Pure Rust, Zero OpenSSL)

To keep Vectrune's cross-platform release archives (Linux, Windows, macOS Intel & Apple Silicon) completely self-contained without system OpenSSL dependencies:

| Layer | Recommended Crate | Rationale |
|---|---|---|
| TLS engine | `rustls` (with `ring` or `aws-lc-rs`, matching existing `jsonwebtoken` `rust_crypto`) | Memory-safe, pure Rust/FIPS-capable, native TLS 1.3 + ALPN + custom `ClientCertVerifier` |
| Axum HTTPS server | `axum-server` (`tls-rustls` feature) or `tokio-rustls` acceptor | Clean Axum `Router` integration, exposes peer certificate chain via `ConnectInfo` / request extensions |
| Certificate parsing | `x509-parser` + `rustls-pemfile` | Extract CN, SAN DNS/URI (SPIFFE), issuer, validity dates, SHA-256 fingerprint |
| Dev self-signed | `rcgen` | Zero-config `mode = self_signed` for local dev |
| ACME (Phase 2) | `tokio-rustls-acme` or `instant-acme` | Native `tls-alpn-01` & `http-01` auto-renewal |

### CLI Integration
- `vectrune run app.rune --tls-cert cert.pem --tls-key key.pem` (override `@TLS` paths at runtime)
- `vectrune check app.rune` validates:
  - `@App tls = <Name>` references an existing `@TLS/<Name>`
  - `@Authentication type = mtls` warns if `@App` has no `@TLS` with `client_ca` or `mode = proxy`
  - `min_version`, `client_auth`, and file readability diagnostics (non-blocking warnings for `env(...)`)
- `vectrune doctor` inspects certificate expiration dates and TLS readiness.

---

## 5. Proposed Rollout Phases

- **Phase 1 (Core TLS + mTLS + Proxy + API Studio UI):**
  - `@TLS` with `mode = manual`, `mode = self_signed`, `mode = proxy`
  - `min_version`, `hsts`, `redirect_http`, PEM hot-reload (`reload_interval`)
  - Native mTLS (`client_ca`, `client_auth = optional | required`) + `@Authentication type = mtls` + `auth.claims` x509 metadata + OpenAPI `mutualTLS`
  - TLS/mTLS configuration card & simulator toggle in **Rune API Studio**
  - Integration tests covering TLS 1.2/1.3, HTTP→HTTPS redirect, HSTS header, mTLS valid/untrusted/missing cert, and trusted-proxy spoofing protection
- **Phase 2 (Zero-Ops ACME & Revocation):**
  - `mode = acme` (`tls-alpn-01` and `http-01`) with disk cache & background renewal
  - Optional CRL / OCSP stapling support for enterprise mTLS

---

## 6. Open Questions for Review

1. **Crypto backend:** Stick with `ring` (already in the dependency tree via `rustls`/`reqwest`, smallest cross-compile footprint) or opt into `aws-lc-rs` (FIPS option, requires CMake/NASM on Windows CI)? *(Recommendation: `ring` for Phase 1 to keep Linux/Windows/Intel macOS CI builds fast and zero-dependency.)*
2. **Scope of Phase 1:** Ship `manual` + `self_signed` + `mtls` + `proxy` in Phase 1, and `acme` in Phase 2 — or include `acme` (`tls-alpn-01`) in Phase 1 as well?
3. **GraphQL + TLS:** Should `@App type = GraphQL` share the exact same `@TLS` + `@Authentication` + `rate_limit` middleware stack in Pass 2 when GraphQL support is added to Rune API Studio? *(Recommendation: Yes — share one transport & security layer across REST and GraphQL.)*
