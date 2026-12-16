# Central to PostgreSQL — port plan

Status: **phases 1-5 landed and gated. Central is Postgres-backed.** A
configured `NETCORE_CENTRAL_DATABASE_URL` switches the service to PostgreSQL.
Platform staff are served on a `BYPASSRLS` connection; business sessions are
served on a second connection that switches to `netcore_app`, sets the tenant
for the duration of one transaction, and runs the same SQL under row-level
security. Both Playwright suites pass with Central on PostgreSQL. Unset, the
service still runs the SQLite development backend, where the full HTTP and
browser suites also run. The remaining caveats are listed at the end; read
them before repeating the claim.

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
against Postgres — which it now does; the deletion decision is the remaining
step.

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

Two connections, with one narrow seam between them:

- **`netcore_platform`** (`BYPASSRLS`): schema migration, owner seeding,
  platform-staff requests, and the authentication lookup by token hash /
  username. The auth queries are fixed SQL in one module — no request input is
  interpolated into them.
- **`netcore_app`** (RLS): every business-scoped request. It logs in as the
  service role and runs `SET ROLE netcore_app` once at startup, or logs in
  directly as `netcore_app` when `NETCORE_CENTRAL_APP_DATABASE_URL` is set.
  Startup verifies `current_user` and fails if it is not `netcore_app`. Each
  tenant call opens a transaction, runs
  `set_config('netcore.business_id', $1, true)` with the value from the
  authenticated session (`state.scope()`), executes, and commits. The `true`
  makes the setting transaction-local, so the next borrower of the connection
  starts unscoped. Client-supplied tenant ids never reach the GUC.

Role membership runs one way: `GRANT netcore_app TO netcore_platform`, added to
`database/tests/postgres_bootstrap.sql`. Platform staff can drop to the
row-level-security role; `netcore_app` can never become `netcore_platform`.
Set `NETCORE_CENTRAL_APP_DATABASE_URL` to a dedicated `netcore_app` login when
the deployment would rather not grant membership to the service role.

Handlers that serve both audiences keep the explicit
`$n::text IS NULL OR business_id = $n` filter alongside RLS. Neither layer is
trusted to be the only one. Handlers that are platform-only call
`require_platform` and answer HTTP 403 to a business session.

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
returning, which keeps borrowed row lifetimes inside the driver call.

There are two connections, each behind an async mutex, in `PgDb`: platform and
tenant. This is not a pool. It serialises all Central database access, which is
acceptable at the current scale and is deliberately the smallest change that
makes the tenant boundary real. A `deadpool-postgres` pool per role is a
performance change, not a correctness change, and can land without touching the
RLS seam. Do not describe this as pool-backed.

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
   Postgres.
3. **Platform routes. Done.** Businesses, routers, support, settings, audit and
   dashboard. Gate passed for this surface: business
   create/list/detail/patch/status, routers, settings round-trip, ticket body
   and resolution, dashboard totals and audit entries, all through
   `smoke-central-pg.ps1`. Business reads now run on the tenant connection;
   business writes outside this surface answer 403, not 501.
4. **Billing and licensing. Done.** Plans (create, list, patch), licences
   (issue, list, detail, revoke, public key), releases, invoices (issue, list,
   detail, void), payments (record, list), idempotent replay and the
   manual-only refusal. Licences and payments each commit in one transaction;
   invoice numbers are allocated under `pg_advisory_xact_lock`. Gate passed in
   `smoke-central-pg.ps1`: invoice `PCI-2026-00001`, balance 4000 after a
   1000 payment, replay returns the original receipt, overpayment 409,
   `mpesa_stk` 422, void refused when paid and honoured when unpaid, licence
   signature 64 bytes of hex, public key 64 hex, business detail shows one
   professional licence and one subscription, dashboard
   `mrr=250000 outstanding=4000`, and every action present in the audit trail.
5. **Tenant connection and browser suites. Done.** `PgDb` holds a second
   connection as `netcore_app`, verifies `current_user`, and exposes
   `tenant_query`, `tenant_query_opt`, `tenant_query_one`, `tenant_execute` and
   `tenant_write_payment`. Each opens a transaction, sets the tenant, runs the
   statement, and commits. A business session now reads its own dashboard,
   business row, routers, tickets, settings, audit trail, invoices and
   payments; it pays its own invoice through the tenant transaction. User
   create, list, patch, deactivation, role change and password reset for a
   business account also run on the tenant connection, so a business owner
   cannot create a user outside its own business even if the body names one.
   Another tenant's business, ticket, invoice, payment or user is a 404.
   Platform-only handlers return 403. The customer detail handler runs its
   three tenant reads on the tenant connection. Gate passed in
   `smoke-central-pg.ps1`: the old 501 boundary is gone, replaced by scoped
   reads, a tenant payment, a business-created user forced into its own
   tenant, cross-tenant 404s, platform-write 403s, and a direct psql RLS proof
   (`netcore_app` sees 0 invoices unscoped; 3 invoices, 1 business and 2 users
   scoped to business A). Both `e2e:central` and `e2e:paid` pass with Central
   on PostgreSQL: `-Playwright` runs the platform console suite, `-Paid` adds
   the router console suite with a licensed agent. Zero console errors.
6. **CI and packaging. Next.** The `console` job gets a `postgres:18` service
   and a `NETCORE_CENTRAL_DATABASE_URL`; the RLS job keeps its own database.
   Local Windows runs use a throwaway cluster like
   `scripts/test-postgres-rls.ps1`. Gate: first green CI run recorded in
   `DEVELOPMENT-STATUS.md`.
7. **Decide the SQLite path.** Recommendation: drop SQLite from
   `netcore-central` and make Postgres the only Central backend. The agent
   keeps SQLite. Keeping two SQL dialects forever doubles every fix for no
   product gain; local development runs the same throwaway cluster the tests
   use. This is a repository decision, not a runtime mode.

## Non-negotiables

- The GUC for a business session comes from the authenticated session, never
  from a request field. A platform session acting on a business passes the
  target id taken from the row it just read (user management) or from the
  creation request it is authorised to make; platform authority is not widened
  by this.
- Business requests run as `netcore_app`; platform requests as
  `netcore_platform`. A route does not choose its own role from client input.
- A failed connection fails the request. No silent fallback to SQLite when a
  DSN is configured.
- Payments and licence issue remain transactional. A half-applied payment is
  worse than a refused one.
- The Postgres-backed claim is allowed because phase 5 is green. It does not
  extend to TLS, pooling, or CI: those are still open and named below.

## Open items behind the claim

- **No TLS.** `NoTls` only; transport encryption is unverified.
- **No pool.** Two mutex-guarded connections, not a pool. Correct, not fast.
- **CI unrun.** The `postgres:18` job exists but has never executed here.
- **Login still uses `BYPASSRLS`.** The `SECURITY DEFINER` hardening above is
  not written.
- **Self-service auth stays keyed by session identity.** Password change,
  logout and `me` act on the user id in the verified token; they do not take a
  tenant from the request. They run on the platform connection because the
  session row must be found before the tenant is known. User listing, user
  management and business summary run on the tenant connection.
- **Audit writes use the control-plane connection.** `audit_log` accepts
  platform rows (`business_id NULL`) and carries an explicit tenant id for
  business actions; reading the trail is tenant-scoped.

## Test harness

`scripts/smoke-central-pg.ps1` initialises a throwaway PostgreSQL cluster with
the same binaries as `test-postgres-rls.ps1`, applies `0001_init.postgres.sql`
and the role bootstrap as the administrator role, starts `netcore-central`
with `NETCORE_CENTRAL_DATABASE_URL` and `NETCORE_CENTRAL_MIGRATE=0`, and drives
the phase-2 to phase-5 surface. Ports and data directories are temporary and
removed on exit; the owner password, role password and token secret are
generated per run.

`-Playwright -NodeBin <dir>` creates a second empty database, applies the same
schema and grants, and runs `npm run e2e:central` with Central pointed at it.
Adding `-Paid -AgentExe <path>` creates a third empty database and runs
`npm run e2e:paid` with Central on Postgres and the agent on its own SQLite,
like a real appliance.

`pg_ctl start` goes through `System.Diagnostics.Process` without redirection
because the postmaster inherits the pipe and would otherwise hold the caller
open forever.
