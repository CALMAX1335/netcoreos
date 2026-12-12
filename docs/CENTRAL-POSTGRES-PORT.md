# Central to PostgreSQL — port plan

Status: **phases 1-2 landed and gated; phases 3-5 not started.** A configured
`NETCORE_CENTRAL_DATABASE_URL` switches the service to PostgreSQL, and the
authentication and user-management routes are served by it. Platform, billing
and licensing routes answer HTTP 501 `backend_not_ported` on that backend
instead of silently reading SQLite. Unset, the service still runs the SQLite
development backend; the full Central HTTP and browser suites run there.
Do not call Central "Postgres-backed" as a product claim until phase 5 passes.

## What already landed

`netcore_api::auth::AuthStore` no longer hands out `&Db`. It asks for two rows,
asynchronously, because a network database cannot block the request thread:

```rust
async fn session_by_token_hash(&self, hash: &str) -> Result<Option<SessionRecord>, ApiError>;
async fn user_by_id(&self, id: &str) -> Result<Option<UserRecord>, ApiError>;
```

`authenticate()` and the `AuthUser` extractor contain no SQL. The agent
implements the trait against SQLite; Central dispatches to SQLite or Postgres
from the same extractor. `SessionRecord.revoked` and `UserRecord.active` are
booleans, so each backend owns its integer/boolean conversion. The unused
`tenant()` method is gone.

Phase 2 lives in `netcore-central/src/routes/auth_pg.rs` and
`netcore-central/src/pg.rs`. The SQLite handlers remain untouched and branch
away when a Postgres handle is present. That duplication is deliberately
temporary: phase 7 deletes the SQLite Central path once the browser suite runs
against Postgres.

## Measured surface

| Item | Count |
| --- | --- |
| Central source (`main`, `state`, four route modules) | 2,901 lines |
| Statement calls (`query_row`, `prepare`, `execute`, `query_map`) | 90 |
| Typed row reads (`Row::get`) | 205 |
| Tables in the SQLite schema | 16 |
| Explicit transactions | 4 (`billing` x2, `licensing` x1, `platform` settings x1) |

Dialect deltas, from the actual queries:

| SQLite today | Postgres |
| --- | --- |
| `?1` … `?n` placeholders | `$1` … `$n` |
| `QueryReturnedNoRows` handled by hand | `query_opt` / `Option<Row>` |
| `active`, `revoked` stored as `INTEGER 0/1` | `BOOLEAN` |
| Timestamps stored as RFC3339 `TEXT` | `TIMESTAMPTZ` |
| `features_json` / plan features as `TEXT` | `JSONB` |
| invoice `issue_date`, `due_date` as `TEXT` | `DATE` |
| `COUNT(*)` read as `i64` | `i64` (same) |
| `ON CONFLICT(key) DO UPDATE` (settings) | same syntax |
| `LIMIT ?n OFFSET ?n` | `LIMIT $n OFFSET $n` |
| no `INSERT … RETURNING`, no `COLLATE`, no `datetime()` | no change needed |

## The RLS constraint that shapes the design

The Postgres schema forces row-level security on `users`, `sessions`,
`businesses`, and every business-scoped table. A connection with no
`netcore.business_id` sees **zero** rows. That means:

1. Login cannot query `users` as `netcore_app` before the tenant is known.
2. A platform session (`business_id IS NULL`) is invisible to `netcore_app`
   even when scoped.

Two pools, with a narrow seam between them:

- **`netcore_platform`** (`BYPASSRLS`): schema migration, owner seeding,
  platform-staff requests, and the authentication lookup by token hash /
  username. The auth queries are fixed SQL in one module — no request input is
  interpolated into them.
- **`netcore_app`** (RLS): every business-scoped request. The handler opens a
  transaction, runs `SET LOCAL netcore.business_id = $1` with the value from
  the authenticated session (`state.scope()`), and does all its work inside
  that transaction. Client-supplied tenant ids never reach the GUC.

Recommended hardening before production: replace the platform-role auth lookup
with a `SECURITY DEFINER` function such as
`netcore_authenticate(token_hash text)` that returns only
`(session_id, user_id, expires_at, revoked, username, role, active)`. That
removes `BYPASSRLS` from the login path. It is a schema change and gets its own
migration and RLS test.

## Client choice

Chosen: **`tokio-postgres` 0.7** with the `with-chrono-0_4` feature. The auth
seam is already async, so the driver fits the request path without
`spawn_blocking`, and each query method reads rows into owned structs before
returning, which keeps borrowed row lifetimes inside the driver call. One
connection sits behind an async mutex for now, in `PgDb`. That serialises
database access and is candidly not the final shape: phase 3 introduces the
two pools described above (`netcore_platform`, `netcore_app`) with
`deadpool-postgres` or an equivalent, and the mutex disappears.

Rejected: the synchronous `postgres` crate behind `spawn_blocking` (an extra
thread hop on every authenticated request, and the borrow rules make the
extractor harder to keep `Send`), and a SQL-rewriting shim that emulates
rusqlite on Postgres (the boolean, timestamp, JSONB and DATE deltas leak
through and fail at row-decode time instead of compile time).

Constraint: this path uses `NoTls`. Acceptable for a loopback socket, a Unix
socket, or a private network with TLS terminated by the platform. TLS to the
database requires a connector and a separate verification run; do not claim
encrypted database transport before that.

## Phases and gates

Each phase ends green on the gate before the next starts.

1. **Config and connection. Done.** `NETCORE_CENTRAL_DATABASE_URL` set →
   Postgres; unset → SQLite (dev and smoke). Unreachable URL fails startup,
   never falls back silently. `/healthz` reports `database: postgres|sqlite`.
   `NETCORE_CENTRAL_MIGRATE=1` applies the schema on boot; off by default
   because a deployment applies migrations with an administrator role. The
   gate passed: live connect against the local PostgreSQL 18.1 throwaway
   cluster; SQLite path unchanged.
2. **Authentication. Done.** Login, logout, `me`, password change, user
   list/create/patch. Auth lookup through the platform role; sessions, users
   and audit rows written there too, scoped in the handler. Gate passed:
   `scripts/smoke-central-pg.ps1` covers platform and business login, scoped
   user listing, cross-tenant patch refused 404, session revoked on
   deactivation, login refused while disabled, owner password reset,
   self-service password change, logout revocation, audit rows written in
   Postgres, and the 501 boundary for unported routes.
3. **Platform routes. Next.** Businesses, plans, licences, routers, support,
   settings, audit, dashboard. Licence signing stays in memory; only storage
   changes. Gate: full Central HTTP smoke against Postgres, including
   `business detail ok licence=professional subscriptions=1`, settings
   round-trip, ticket body, audit entries.
4. **Billing.** Invoices, manual payments, idempotency, overpayment refusal.
   The payment path keeps one transaction per confirmation; the idempotency
   unique key is per tenant. Gate: replay returns the original receipt, second
   credit is impossible, overpayment is 409, `mpesa_stk`/`paywave` remain 422.
5. **Browser suite.** `npm run e2e:central` against a Postgres-backed Central;
   licence download still verifies offline in `scripts/smoke-e2e.ps1`.
   Gate: both Playwright suites green, zero console errors.
6. **CI and packaging.** The `console` job gets a `postgres:18` service and a
   `NETCORE_CENTRAL_DATABASE_URL`; the RLS job keeps its own database. Local
   Windows runs use a throwaway cluster like `scripts/test-postgres-rls.ps1`.
   Gate: first green CI run recorded in `DEVELOPMENT-STATUS.md`.
7. **Decide the SQLite path.** Recommendation: once 2–5 are green, drop SQLite
   from `netcore-central` and make Postgres the only Central backend. The
   agent keeps SQLite. Keeping two SQL dialects forever doubles every fix for
   no product gain; local development runs the same throwaway cluster the
   tests use. This is a repository decision, not a runtime mode.

## Non-negotiables

- The GUC comes from the authenticated session, never from a request field.
- Business requests run as `netcore_app`; platform requests as
  `netcore_platform`. A route does not choose its own role from client input.
- A failed connection fails the request. No silent fallback to SQLite when a
  DSN is configured.
- Payments and licence issue remain transactional. A half-applied payment is
  worse than a refused one.
- No claim of Postgres support in `README`, `INSTALL`, or `DEVELOPMENT-STATUS`
  until phase 5 is green.

## Test harness

`scripts/smoke-central-pg.ps1` (built) initialises a throwaway PostgreSQL
cluster with the same binaries as `test-postgres-rls.ps1`, applies
`0001_init.postgres.sql` and the role bootstrap as the administrator role,
starts `netcore-central` with `NETCORE_CENTRAL_DATABASE_URL` and
`NETCORE_CENTRAL_MIGRATE=0`, and drives the phase-2 surface. Ports and data
directories are temporary and removed on exit; the owner password, role
password and token secret are generated per run. `pg_ctl start` goes through
`System.Diagnostics.Process` without redirection because the postmaster
inherits the pipe and would otherwise hold the caller open forever.
