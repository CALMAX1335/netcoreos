# NetCore OS agent API

Base path: `/api/v1`. The agent binds to `127.0.0.1:8080` by default and is
reached through the router's web server. It is never exposed to the WAN by
default.

All request and response bodies are JSON. All timestamps are RFC 3339 UTC.
All money is integer minor units (`*_cents`); there are no floating point
amounts anywhere.

## Authentication

`POST /auth/login` with `{"username","password"}` returns:

```json
{
  "token": "v1.<payload>.<signature>",
  "expires_at": 1765310400,
  "user": { "id": "...", "username": "admin", "role": "business_owner" }
}
```

Send `Authorization: Bearer <token>` on every subsequent request. Tokens are
HMAC-SHA256 signed and bound to a server-side session row. Revocation is
immediate: the session table is checked on every request and the role is
re-read from the user row, so a demotion takes effect without waiting for
token expiry.

Failed logins are rate limited per client address: five failures in fifteen
minutes lock the source for fifteen minutes.

Errors use one envelope:

```json
{ "error": { "code": "validation_failed", "message": "human readable" } }
```

| Status | When |
| --- | --- |
| 401 | missing, malformed, expired or revoked token; bad credentials |
| 403 | authenticated but lacking the permission, or feature not licensed |
| 404 | resource does not exist |
| 409 | state conflict (duplicate, already paid, last owner) |
| 422 | validation failure |
| 429 | rate limited |
| 503 | dependency unavailable (system adapter, unconfigured provider) |

## Permissions

Roles: `business_owner`, `business_admin`, `network_technician`,
`finance_officer`, `read_only`. Permissions are checked server-side per
route; hiding a button in the console is not a control.

## Endpoints

### Session

| Method | Path | Notes |
| --- | --- | --- |
| POST | `/auth/login` | issues a token |
| POST | `/auth/logout` | revokes the current session |
| GET | `/auth/me` | user, tenant, edition, enabled features |
| POST | `/auth/password` | requires the current password; revokes other sessions |

### System

| Method | Path | Notes |
| --- | --- | --- |
| GET | `/system/info` | hostname, model, kernel, load, memory, storage |
| GET | `/system/status` | info plus counts, revenue today, outstanding |
| GET | `/system/license` | edition, features, expiry, verification state |
| GET | `/system/logs?lines=200` | kernel log; `501` if the adapter cannot read it |
| GET/PUT | `/system/settings` | key/value settings |
| GET | `/system/audit?limit=100` | audit trail |
| GET/POST | `/users` | list and create administrators |
| PATCH/DELETE | `/users/:id` | role, active flag, password reset |
| GET | `/updates` | update history |
| POST | `/updates/check` | signed manifest check; `501` until the client ships |
| POST | `/backup/export` | encrypted export, base64 body |
| POST | `/backup/restore` | requires `confirm: "RESTORE"` |

### Network

| Method | Path | Notes |
| --- | --- | --- |
| GET | `/interfaces` | state, addresses, counters |
| PATCH | `/interfaces/:name` | enable, MTU, MAC |
| GET/POST | `/routes` | list, add |
| DELETE | `/routes/:id` | remove |
| GET/POST | `/firewall/rules` | list, add |
| DELETE | `/firewall/rules/:id` | remove |
| GET/POST | `/nat/rules` | port forwards |
| DELETE | `/nat/rules/:id` | remove |
| GET | `/dhcp/leases` | active leases |
| GET/PUT | `/dns` | upstream servers and local domain |
| GET/POST | `/vpn/peers` | WireGuard peers |
| POST | `/vpn/peers/delete` | body carries interface and public key |
| GET | `/monitoring/traffic` | interface counters and state |
| GET | `/bandwidth/profiles` | shaping profiles |

### Subscribers

| Method | Path | Notes |
| --- | --- | --- |
| GET/POST | `/billing/customers` | search with `?search=` |
| GET/PATCH/DELETE | `/billing/customers/:id` | detail includes subscriptions and invoices |
| GET/POST | `/billing/packages` | packages |
| PATCH | `/billing/packages/:id` | price, speed, grace, active |
| GET/POST | `/billing/subscriptions` | |
| POST | `/billing/subscriptions/:id/activate` | requires a paid invoice |
| POST | `/billing/subscriptions/:id/cancel` | |
| GET/POST | `/billing/invoices` | creation issues immediately |
| GET | `/billing/invoices/:id` | head and lines |
| POST | `/billing/invoices/:id/issue` | draft to issued |
| POST | `/billing/invoices/:id/payments` | verified payment |
| GET | `/billing/payments` | receipt list |
| GET/POST | `/billing/expenses` | |
| DELETE | `/billing/expenses/:id` | |
| GET | `/billing/reports/summary` | collections, expenses, outstanding |
| GET | `/billing/reports/collections?from=&to=` | grouped by day and method |
| POST | `/billing/renewals/run` | advances the lifecycle |
| GET | `/billing/sms/wallet` | credits and provider state |
| GET | `/billing/sms/messages` | history |
| POST | `/billing/sms/send` | `503` unless a provider adapter is deployed |

### Hotspot and PPPoE

| Method | Path | Notes |
| --- | --- | --- |
| GET/POST | `/hotspot/users` | |
| PATCH/DELETE | `/hotspot/users/:id` | delete refuses while sessions are open |
| GET/POST | `/hotspot/vouchers` | generation returns the plaintext codes once |
| GET | `/hotspot/vouchers/print?batch=` | plain-text print sheet |
| GET | `/hotspot/sessions` | `?active=false` for history |
| DELETE | `/hotspot/sessions/:id` | admin disconnect |
| GET/POST | `/pppoe/users` | |
| PATCH/DELETE | `/pppoe/users/:id` | |
| GET | `/pppoe/sessions` | |
| DELETE | `/pppoe/sessions/:id` | admin disconnect |

### Public captive portal

These routes are unauthenticated by design and are the only ones that may be
reached from the hotspot network.

| Method | Path | Notes |
| --- | --- | --- |
| GET | `/portal/branding` | operator branding settings |
| POST | `/portal/login` | username and password |
| POST | `/portal/voucher` | one-time voucher code |

### Events

`GET /events?token=<token>` upgrades to a WebSocket. The token is a normal
session token; browsers cannot set headers on a WebSocket handshake, so it
travels in the query string. The socket emits a telemetry frame every five
seconds, and closes when the session is revoked on the next reconnect.

## Payment rules the API enforces

1. `method` may be `cash`, `bank_transfer` or `mpesa_manual` for manual
   recording. `mpesa_stk` and `paywave` return `422
   gateway_verification_required`: they can only be confirmed by a
   server-side call to the gateway.
2. `idempotency_key` is required, at least eight characters, unique per
   tenant. A replay returns the original receipt and never credits twice.
3. An overpayment is rejected, not clamped.
4. A fully paid invoice linked to a subscription extends the period and
   re-applies the subscriber policy. Early payment never truncates paid time.

## Backup format

`NCBK1`:

```
magic "NCBK1" (5) || salt (16) || nonce (24) || XChaCha20-Poly1305 ciphertext
```

Key: Argon2id over the operator passphrase and the random salt. A full
backup includes password hashes and must be handled as a secret. The
redacted export drops `sessions` and replaces `password_hash` and
`mfa_secret` with `[redacted]`.

## NetCore Central (platform API)

Same base path and error envelope. Central is the platform operator's
service: platform staff (`platform_owner`, `platform_support`) have no
business scope, and a business account is pinned to its own `business_id` on
every query.

| Method | Path | Notes |
| --- | --- | --- |
| POST | `/auth/login` | owner or business user |
| GET | `/dashboard` | platform totals |
| GET/POST | `/businesses` | ISP tenants |
| GET/PATCH | `/businesses/:id` | |
| GET/POST | `/invoices` | platform invoices to a business |
| POST | `/invoices/:id/payments` | manual methods only; gateway methods 422 |
| GET/POST | `/plans` | editions and prices |
| GET/POST | `/licenses` | issue a signed licence |
| GET | `/licenses/:id` | claims and signature |
| POST | `/licenses/:id/revoke` | |
| GET | `/license-public-key` | Ed25519 verifying key, hex; `503` without a signing key |
| GET/POST | `/releases` | release manifest |

A licence is a claims document plus an Ed25519 signature. The router needs
only `GET /license-public-key` and the JSON file; it verifies offline and
never calls Central at boot.
