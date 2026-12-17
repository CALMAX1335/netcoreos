# Central on PostgreSQL — completed port

Status: **phases 1-7 landed and gated. PostgreSQL is Central's only datastore.**
`NETCORE_CENTRAL_DATABASE_URL` is required; an absent or unreachable URL fails
startup. There is no SQLite backend in `netcore-central`, and `rusqlite` is not
in its dependency graph: the SQLite wrapper in `netcore-api` sits behind the
`sqlite` feature, enabled only by the agent. The router agent keeps SQLite on
its own device.

Platform staff are served on a `BYPASSRLS` connection pool; business sessions
are served on a second pool that switches to `netcore_app`, sets the tenant
for the duration of one transaction, and runs the same SQL under row-level
security. Authentication — login, session lookup, logout, password change —
runs on that second pool as `netcore_app` through narrow
`SECURITY DEFINER` functions owned by `netcore_auth`, so the login path does
not ride on `BYPASSRLS`. Transport to PostgreSQL is rustls: outside
`NETCORE_DEV=1` both URLs must set `sslmode=require` and the server
certificate is verified against the bundled Mozilla roots plus any CA named
by `NETCORE_CENTRAL_DATABASE_CA`. Both HTTP and browser suites pass with
Central on PostgreSQL, and `scripts/test-central-tls-pool.ps1` proves TLS and
pool growth on a throwaway cluster. The remaining caveats are listed at the
end; read them before repeating the claim.

## Why the port was done

Central holds the platform operator's tenants. Tenant isolation is enforced
twice: every query filters on the authenticated session's business, and the
PostgreSQL schema applies row-level security to `netcore_app`. Keeping a
second SQLite dialect for Central would have meant maintaining that boundary
twice and fixing every bug twice, for no product gain. The agent's embedded
SQLite file stays — it is the right store for a single router.

The AuthStore seam was introduced before the port:

```rust
async fn session_by_token_hash(&self, hash: &str) -> Result<Option<SessionRecord>, ApiError>;
async fn user_by_id(&self, id: &str) -> Result<Option<UserRecord>, ApiError>;
```

`authenticate()` and the `AuthUser` extractor contain no SQL. The agent
implements the trait against SQLite; Central implements it in `state.rs` over
`PgDb`. `SessionRecord.revoked` and `UserRecord.active` are booleans, so each
backend owns its integer/boolean conversion.

## Port accounting (pre-port SQLite baseline)

Recorded when the port was scoped, kept as a record of the size of the job.

| Item | Count |
| --- | --- |
| Central source (`main`, `state`, four route modules) | 2,901 lines |
| Statement calls (`query_row`, `prepare`, `execute`, `query_map`) | 90 |
| Typed row reads (`Row::get`) | 205 |
| Tables in the SQLite schema | 16 |
| Explicit transactions | 4 (`billing` x2, `licensing` x1, `platform` settings x1) |

Dialect deltas that the port resolved:

| SQLite baseline | Postgres |
| --- | --- |
| `?1` … `?n` placeholders | `$1` … `$n` |
| `QueryReturnedNoRows` handled by hand | `query_opt` / `Option<Row>` |
| `active`, `revoked` stored as `INTEGER 0/1` | `BOOLEAN` |
| Timestamps stored as RFC3339 `TEXT` | `TIMESTAMPTZ` |
| `features_json` / plan features as `TEXT` | `JSONB` |
| invoice `issue_date`, `due_date` as `TEXT` | `DATE` |
| `ON CONFLICT(key) DO UPDATE` (settings) | same syntax |
| `LIMIT ?n OFFSET ?n` | `LIMIT $n OFFSET $n` |

## Layout

- `pg.rs` — `PgDb`: platform and tenant connection pools, TLS setup, schema,
  auth rows, users, audit, invoices, payments, licences, settings.
- `main.rs` — config, startup, `/healthz` (`database: postgres`), signing key
  loading.
- `state.rs` — `AppState`, `AuthStore` impl over `PgDb`, audit helper, scope
  decision and its unit tests.
- `routes/auth.rs`, `routes/platform.rs`, `routes/billing.rs`,
  `routes/licensing.rs` — the full HTTP surface.

## The RLS constraint that shaped the design

The Postgres schema forces row-level security on `users`, `sessions`,
`businesses`, and every business-scoped table. A connection with no
`netcore.business_id` sees **zero** rows. That means:

1. Login cannot query `users` as `netcore_app` before the tenant is known.
2. A platform session (`business_id IS NULL`) is invisible to `netcore_app`
   even when scoped.

Two pools, with one narrow seam between them:

- **`netcore_platform`** (`BYPASSRLS`): schema migration, owner seeding and
  platform-staff requests. Platform staff need cross-tenant read and write for
  businesses, licences, billing and support; no authentication query runs on
  this pool.
- **`netcore_app`** (RLS): every business-scoped request and every
  authentication call. Each pooled connection logs in as the service role and
  runs `SET ROLE netcore_app` as it is created, or logs in directly as
  `netcore_app` when `NETCORE_CENTRAL_APP_DATABASE_URL` is set. Startup
  verifies `current_user` and fails if it is not `netcore_app`. Each tenant
  call opens a transaction, runs `set_config('netcore.business_id', $1, true)`
  with the value from the authenticated session (`state.scope()`), executes,
  and commits. The `true` makes the setting transaction-local, so the next
  borrower of the connection starts unscoped. Client-supplied tenant ids never
  reach the GUC.

Role membership runs one way: `GRANT netcore_app TO netcore_platform`, added to
`database/tests/postgres_bootstrap.sql`. Platform staff can drop to the
row-level-security role; `netcore_app` can never become `netcore_platform`.
The switch runs once per physical connection, before deadpool hands it to a
request; recycling an idle connection never re-runs SQL. Set
`NETCORE_CENTRAL_APP_DATABASE_URL` to a dedicated `netcore_app` login when
the deployment would rather not grant membership to the service role.

Handlers that serve both audiences keep the explicit
`$n::text IS NULL OR business_id = $n` filter alongside RLS. Neither layer is
trusted to be the only one. Handlers that are platform-only call
`require_platform` and answer HTTP 403 to a business session.

### Definer authentication

Login, token resolution and password change must read `users` and `sessions`
before a tenant is known; an unscoped `netcore_app` sees zero rows there.
`database/migrations/central/0002_auth_functions.postgres.sql` defines eight
narrow `SECURITY DEFINER` functions (token authentication, user by id, login
lookup, session create, touch login, session revoke, password hash, password
change). `postgres_bootstrap.sql` creates `netcore_auth` — `NOLOGIN`,
`BYPASSRLS` — transfers the functions to it, revokes `EXECUTE` from `PUBLIC`
and grants it only to `netcore_app`. Each function pins
`SET search_path = pg_catalog`, qualifies its table references and returns
only the columns its caller needs. `PgDb` calls them on the tenant connection;
the platform connection serves no authentication query. `PgDb::connect`
checks that all eight functions resolve and are executable by `netcore_app`
and fails startup otherwise. `database/tests/postgres_rls.sql` asserts
`prosecdef`, ownership, the pinned `search_path`, the `EXECUTE` privileges and
the behaviour of each function while unscoped, including that a session cannot
claim another business and that a password change keeps only the caller's
session.

## Client choice, pools and TLS

Chosen: **`tokio-postgres` 0.7** with the `with-chrono-0_4` feature, behind
**`deadpool-postgres` 0.15**. The auth seam is already async, so the driver
fits the request path without `spawn_blocking`, and each query method reads
rows into owned structs before returning, which keeps borrowed row lifetimes
inside the driver call.

`PgDb` holds two pools, platform and tenant. Each pool holds up to
`NETCORE_CENTRAL_DB_POOL_SIZE` connections (default 8, allowed 1 to 64); a
request waits up to `NETCORE_CENTRAL_DB_POOL_TIMEOUT` seconds (default 30) for
a free connection before failing. The tenant pool creates each connection
through a small `deadpool_postgres::Connect` implementation so `SET ROLE
netcore_app` runs once per physical connection.

Transport is **rustls** (ring provider) through `tokio-postgres-rustls`:
certificate roots are the bundled `webpki-roots` Mozilla set plus optional PEM
roots from `NETCORE_CENTRAL_DATABASE_CA`. There is no unverified mode. The
URL's `sslmode` is parsed by `tokio-postgres`: `disable`, `prefer` (default)
or `require`. With the rustls connector, `prefer` uses verified TLS when the
server offers it and plaintext only when the server says it does not support
TLS; `require` refuses plaintext and refuses a server without TLS. There is
no `verify-ca` / `verify-full` spelling because verification is always on.
When `NETCORE_DEV` is not `1`, startup fails unless the platform URL and the
app URL (when set) both carry `sslmode=require`.

Rejected: the synchronous `postgres` crate behind `spawn_blocking` (an extra
thread hop on every authenticated request, and the borrow rules make the
extractor harder to keep `Send`), and a SQL-rewriting shim that emulates
rusqlite on Postgres (the boolean, timestamp, JSONB and DATE deltas leak
through and fail at row-decode time instead of compile time). The earlier
single mutex-guarded connection per role with `NoTls` was replaced: it
serialised all database access and left the transport unencrypted.

## Phases and gates

Each phase ended green on the gate before the next started.

1. **Config and connection. Done.** `NETCORE_CENTRAL_DATABASE_URL` required;
   absent, malformed or unreachable fails startup, never falls back.
   `/healthz` reports `database: postgres`. `NETCORE_CENTRAL_MIGRATE=1`
   applies the schema on boot; off by default because a deployment applies
   migrations with an administrator role. Live connect proven against the
   local PostgreSQL 18.1 throwaway cluster.
2. **Authentication. Done.** Login, logout, `me`, password change, user
   list/create/patch. Since the definer hardening below, login lookups, session
   resolution and password writes run on the tenant connection as
   `netcore_app` through the `netcore_auth` functions; user management and
   audit writes for platform staff run through the platform pool, scoped
   in the handler. Covered by `scripts/smoke-central-pg.ps1`: platform and business
   login, scoped user listing, cross-tenant patch refused 404, session revoked
   on deactivation, login refused while disabled, owner password reset,
   self-service password change, logout revocation, audit rows written in
   Postgres.
3. **Platform routes. Done.** Businesses, routers, support, settings, audit and
   dashboard. Gate covers business create/list/detail/patch/status, routers,
   settings round-trip, ticket body and resolution, dashboard totals and audit
   entries. Business reads run on the tenant connection; business writes
   outside this surface answer 403, not 501.
4. **Billing and licensing. Done.** Plans (create, list, patch), licences
   (issue, list, detail, revoke, public key), releases, invoices (issue, list,
   detail, void), payments (record, list), idempotent replay and the
   manual-only refusal. Licences and payments each commit in one transaction;
   invoice numbers are allocated under `pg_advisory_xact_lock`. Gate covers
   invoice `PCI-2026-00001`, balance 4000 after a 1000 payment, replay returns
   the original receipt, overpayment 409, `mpesa_stk` 422, void refused when
   paid and honoured when unpaid, licence signature 64 bytes of hex, public key
   64 hex, business detail shows one professional licence and one subscription,
   dashboard `mrr=250000 outstanding=4000`, and every action present in the
   audit trail.
5. **Tenant pool and browser suites. Done.** `PgDb` holds a second pool whose
   connections run as `netcore_app`, verifies `current_user`, and exposes
   `tenant_query`, `tenant_query_opt`, `tenant_query_one`, `tenant_execute` and
   `tenant_write_payment`. Each opens a transaction, sets the tenant, runs the
   statement, and commits. A business session reads its own dashboard,
   business row, routers, tickets, settings, audit trail, invoices and
   payments; it pays its own invoice through the tenant transaction. User
   create, list, patch, deactivation, role change and password reset for a
   business account also run on the tenant connection, so a business owner
   cannot create a user outside its own business even if the body names one.
   Another tenant's business, ticket, invoice, payment or user is a 404.
   Platform-only handlers return 403. Gate covers the scoped reads, a tenant
   payment, a business-created user forced into its own tenant, cross-tenant
   404s, platform-write 403s, and a direct psql RLS proof (`netcore_app` sees 0
   invoices unscoped; 3 invoices, 1 business and 2 users scoped to business A).
   Both `e2e:central` and `e2e:paid` pass with Central on PostgreSQL:
   `-Playwright` runs the platform console suite, `-Paid` adds the router
   console suite with a licensed agent. Zero console errors.
6. **CI and packaging. Prepared.** The `console` job in
   `.github/workflows/ci.yml` runs a `postgres:18` service, creates a separate
   database for each Playwright suite with the schema and role bootstrap, and
   passes `NETCORE_CENTRAL_DATABASE_URL` per suite. The `postgres` job keeps
   its own database for the RLS suite. Both jobs are written and have not run
   on a runner: no remote is configured here. Local Windows runs use a
   throwaway cluster like `scripts/test-postgres-rls.ps1`.
7. **SQLite removal. Done.** `rusqlite` removed from `netcore-central` and its
   SQLite wrapper in `netcore-api` moved behind the `sqlite` feature (enabled
   only by the agent), so `cargo tree -p netcore-central` does not name
   `rusqlite`; the old `*_pg.rs` modules merged into the canonical
   `routes/{auth,platform,billing,licensing}.rs`; old SQLite handlers,
   `CENTRAL_SCHEMA`, the SQLite owner seeding and
   `database/migrations/central/0001_init.sql` deleted;
   `scripts/smoke-central.ps1` replaced by `scripts/smoke-central-pg.ps1` as
   the single Central gate; `scripts/smoke-e2e.ps1` now creates a throwaway
   PostgreSQL cluster and starts Central with `NETCORE_CENTRAL_MIGRATE=0`;
   both Playwright harnesses require `NETCORE_CENTRAL_DATABASE_URL`; docs
   updated. Route structure, tests (66 total), fmt, clippy and the full
   PostgreSQL smoke gate were re-run after the deletion.

Post-port hardening:

- **Definer authentication. Done.** `0002_auth_functions.postgres.sql` adds the
  eight `SECURITY DEFINER` functions; `postgres_bootstrap.sql` creates
  `netcore_auth` (`NOLOGIN`, `BYPASSRLS`), transfers function ownership,
  revokes `EXECUTE` from `PUBLIC` and grants it to `netcore_app`; `PgDb` calls
  the functions on the tenant connection and verifies them at startup; the RLS
  suite proves their metadata, privileges and unscoped behaviour. All script
  harnesses and the CI jobs now apply every `database/migrations/central/
  *.postgres.sql` file in name order before the bootstrap.
- **Database TLS and connection pools. Done.** `PgDb` holds one
  `deadpool-postgres` pool per role, sized by `NETCORE_CENTRAL_DB_POOL_SIZE`
  (default 8, 1..=64) with `NETCORE_CENTRAL_DB_POOL_TIMEOUT` seconds to wait
  for a free connection (default 30). Connections use rustls with certificate
  verification always on: bundled Mozilla roots plus optional PEM roots from
  `NETCORE_CENTRAL_DATABASE_CA`. Outside `NETCORE_DEV=1` both database URLs
  must set `sslmode=require` or startup fails; `require` also refuses a server
  that does not offer TLS. `scripts/test-central-tls-pool.ps1` runs Central in
  production mode against a throwaway PostgreSQL 18.1 cluster with `ssl=on`
  and a private CA generated by OpenSSL:
  - startup succeeds with verified TLS; `pg_stat_ssl` reports TLSv1.3 for
    every pooled connection;
  - with requests held on an `ACCESS EXCLUSIVE` table lock, the tenant pool
    opens a second connection (3 total: 1 platform + 2 tenant) and the
    platform pool opens a second connection (4 total: 2 + 2), all `ssl = true`;
    the requests complete once the lock clears;
  - startup refuses an unknown CA (`UnknownIssuer`), a missing CA file, a URL
    without `sslmode=require` (platform URL and `NETCORE_CENTRAL_APP_DATABASE_URL`),
    pool size 0, pool timeout 0, and a server with `ssl = off`
    (`server does not support TLS`);
  - `NETCORE_CENTRAL_APP_DATABASE_URL` signs the tenant pool in as
    `netcore_app` directly; login and `me` work without `SET ROLE`.

## Non-negotiables

- The GUC for a business session comes from the authenticated session, never
  from a request field. A platform session acting on a business passes the
  target id taken from the row it just read (user management) or from the
  creation request it is authorised to make; platform authority is not widened
  by this.
- Business requests and authentication run as `netcore_app` (authentication
  only through the `SECURITY DEFINER` entry points owned by `netcore_auth`);
  platform staff requests run as `netcore_platform`. A route does not choose
  its own role from client input.
- A failed connection fails the request and startup. There is no silent
  fallback: Central has no second datastore.
- Database transport in production is verified TLS. Outside `NETCORE_DEV=1` a
  database URL without `sslmode=require` fails startup, and there is no
  connector option that skips certificate verification.
- Payments and licence issue remain transactional. A half-applied payment is
  worse than a refused one.

## Open items behind the claim

- **Pool sizing under real load is unproven.** The pool-growth proof holds
  requests on a table lock until each pool opens a second connection; no load
  test has sized `NETCORE_CENTRAL_DB_POOL_SIZE` against a production server's
  `max_connections` (two pools per Central process).
- **CI unrun.** The `postgres` and `console` jobs exist but have never
  executed on a runner here.
- **Self-service auth stays keyed by session identity.** Password change,
  logout and `me` act on the user id in the verified token; they do not take a
  tenant from the request. They resolve the session through the definer
  functions on the `netcore_app` connection. User listing, user management and
  business summary run on the tenant connection; platform staff user
  management runs on the platform connection.
- **Audit writes use the control-plane connection.** `audit_log` accepts
  platform rows (`business_id NULL`) and carries an explicit tenant id for
  business actions; reading the trail is tenant-scoped.

## Test harness

`scripts/smoke-central-pg.ps1` is the single Central gate. It initialises a
throwaway PostgreSQL cluster with the same binaries as
`test-postgres-rls.ps1`, applies every `*.postgres.sql` migration under
`database/migrations/central` in name order and the role bootstrap as the
administrator role, grants login to both roles, starts
`netcore-central` with `NETCORE_CENTRAL_DATABASE_URL` and
`NETCORE_CENTRAL_MIGRATE=0`, and drives the whole HTTP surface. Ports and data
directories are temporary and removed on exit; the owner password, role
password and token secret are generated per run.

`-Playwright -NodeBin <dir>` creates a second empty database, applies the same
schema and grants, and runs `npm run e2e:central` with Central pointed at it.
Adding `-Paid -AgentExe <path>` creates a third empty database and runs
`npm run e2e:paid` with Central on Postgres and the agent on its own SQLite,
like a real appliance.

`scripts/smoke-e2e.ps1` creates its own throwaway cluster and database (port
55434), applies the schema and bootstrap, starts Central on PostgreSQL and the
agent on SQLite, and proves the signed-licence chain and CLI. `-PgBin` points
at the PostgreSQL `bin` directory (default `%TEMP%\netcore-pg\pgsql\bin`).

`scripts/test-central-tls-pool.ps1` runs Central in production mode
(`NETCORE_DEV` unset) against a throwaway cluster with `ssl = on` and a
private CA generated with `openssl` (`-OpenSsl`, default PATH or Git for
Windows). It proves verified TLS on every pooled connection, pool growth for
both pools while requests are held on a table lock, the startup refusals
(unknown CA, missing CA, missing `sslmode=require` on either URL, pool size or
timeout zero, server without TLS), and the dedicated `netcore_app` login.
`-KeepData` keeps the cluster and logs for inspection.

`pg_ctl start` goes through `System.Diagnostics.Process` without redirection
because the postmaster inherits the pipe and would otherwise hold the caller
open forever.
