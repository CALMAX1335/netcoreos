-- NetCore Central — PostgreSQL schema (deployment target).
--
-- STATUS: this file is NOT used by netcore-central 1.0.0. That binary speaks
-- SQLite through rusqlite (see 0001_init.sql). This is the schema the
-- PostgreSQL deployment requires, including the row-level security that the
-- SQLite build cannot provide. The schema and its policies are exercised by
-- scripts/test-postgres-rls.ps1 on PostgreSQL 18.1; wiring the service needs
-- a Postgres client and a per-request `SET LOCAL netcore.business_id = ...`,
-- and that is not shipped yet. Do not describe Central as Postgres-backed
-- until that work lands and is tested.
--
-- Roles:
--   netcore_app       — the service; subject to RLS
--   netcore_platform  — platform staff operations; BYPASSRLS
--
-- Every business-scoped table enables RLS with a policy that compares
-- business_id to `current_setting('netcore.business_id', true)`. A session
-- with no setting sees nothing.
--
-- Trust boundary: any role can set a custom GUC in its own session, so the
-- service must set this value from the authenticated session on every
-- request, never from client-supplied input. RLS is the second line; the
-- first is that the application never forwards a tenant id from the wire.

BEGIN;

CREATE TABLE IF NOT EXISTS schema_migrations (
    version    INTEGER PRIMARY KEY,
    applied_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS businesses (
    id             TEXT PRIMARY KEY,
    name           TEXT NOT NULL,
    business_type  TEXT NOT NULL,
    reg_number     TEXT,
    country        TEXT NOT NULL,
    contact_person TEXT NOT NULL,
    email          TEXT NOT NULL,
    phone          TEXT NOT NULL,
    address        TEXT,
    status         TEXT NOT NULL DEFAULT 'active'
                   CHECK (status IN ('active','suspended','closed','pending_verification')),
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_businesses_status ON businesses(status);

CREATE TABLE IF NOT EXISTS users (
    id            TEXT PRIMARY KEY,
    business_id   TEXT REFERENCES businesses(id) ON DELETE CASCADE,
    username      TEXT NOT NULL UNIQUE,
    password_hash TEXT NOT NULL,
    role          TEXT NOT NULL CHECK (role IN (
                      'platform_owner','platform_support','business_owner',
                      'business_admin','network_technician','finance_officer','read_only')),
    active        BOOLEAN NOT NULL DEFAULT TRUE,
    mfa_secret    TEXT,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_login_at TIMESTAMPTZ
);
CREATE INDEX IF NOT EXISTS idx_users_business ON users(business_id);

CREATE TABLE IF NOT EXISTS sessions (
    id          TEXT PRIMARY KEY,
    business_id TEXT REFERENCES businesses(id) ON DELETE CASCADE,
    user_id     TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    token_hash  TEXT NOT NULL UNIQUE,
    expires_at  BIGINT NOT NULL,
    revoked     BOOLEAN NOT NULL DEFAULT FALSE,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    ip          TEXT
);
CREATE INDEX IF NOT EXISTS idx_sessions_user ON sessions(user_id);
CREATE INDEX IF NOT EXISTS idx_sessions_business ON sessions(business_id);

CREATE TABLE IF NOT EXISTS subscription_plans (
    id                    TEXT PRIMARY KEY,
    name                  TEXT NOT NULL,
    edition               TEXT NOT NULL CHECK (edition IN ('community','professional','enterprise')),
    price_monthly_cents   BIGINT NOT NULL DEFAULT 0 CHECK (price_monthly_cents >= 0),
    price_quarterly_cents BIGINT NOT NULL DEFAULT 0 CHECK (price_quarterly_cents >= 0),
    price_annual_cents    BIGINT NOT NULL DEFAULT 0 CHECK (price_annual_cents >= 0),
    currency              TEXT NOT NULL DEFAULT 'KES',
    routers_max           INTEGER NOT NULL DEFAULT 1 CHECK (routers_max >= 1),
    admins_max            INTEGER NOT NULL DEFAULT 1 CHECK (admins_max >= 1),
    sms_included          INTEGER NOT NULL DEFAULT 0 CHECK (sms_included >= 0),
    features_json         JSONB NOT NULL DEFAULT '[]'::jsonb,
    support_level         TEXT NOT NULL DEFAULT 'standard',
    active                BOOLEAN NOT NULL DEFAULT TRUE,
    created_at            TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS subscriptions (
    id                 TEXT PRIMARY KEY,
    business_id        TEXT NOT NULL REFERENCES businesses(id) ON DELETE CASCADE,
    plan_id            TEXT NOT NULL REFERENCES subscription_plans(id),
    status             TEXT NOT NULL CHECK (status IN ('active','expired','suspended','cancelled')),
    billing_period     TEXT NOT NULL CHECK (billing_period IN ('monthly','quarterly','annual','lifetime')),
    started_at         TIMESTAMPTZ NOT NULL,
    current_period_end TIMESTAMPTZ NOT NULL,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (id, business_id)
);
CREATE INDEX IF NOT EXISTS idx_subscriptions_business ON subscriptions(business_id);

CREATE TABLE IF NOT EXISTS platform_invoices (
    id           TEXT PRIMARY KEY,
    business_id  TEXT NOT NULL REFERENCES businesses(id),
    number       TEXT NOT NULL UNIQUE,
    amount_cents BIGINT NOT NULL CHECK (amount_cents >= 0),
    currency     TEXT NOT NULL DEFAULT 'KES',
    status       TEXT NOT NULL CHECK (status IN ('issued','paid','overdue','void')),
    issue_date   DATE NOT NULL,
    due_date     DATE NOT NULL,
    paid_cents   BIGINT NOT NULL DEFAULT 0 CHECK (paid_cents >= 0),
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (paid_cents <= amount_cents),
    UNIQUE (id, business_id)
);
CREATE INDEX IF NOT EXISTS idx_platform_invoices_business ON platform_invoices(business_id);

CREATE TABLE IF NOT EXISTS platform_payments (
    id              TEXT PRIMARY KEY,
    business_id     TEXT NOT NULL REFERENCES businesses(id),
    invoice_id      TEXT NOT NULL,
    amount_cents    BIGINT NOT NULL CHECK (amount_cents > 0),
    method          TEXT NOT NULL,
    status          TEXT NOT NULL CHECK (status IN ('pending','confirmed','failed','refunded')),
    gateway         TEXT,
    reference       TEXT,
    idempotency_key TEXT NOT NULL,
    paid_at         TIMESTAMPTZ NOT NULL,
    receipt_number  TEXT NOT NULL,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    -- Idempotency is per business, matching netcore-core::payments.
    UNIQUE (business_id, idempotency_key),
    -- A payment cannot name an invoice belonging to another business.
    FOREIGN KEY (invoice_id, business_id)
        REFERENCES platform_invoices(id, business_id)
);
CREATE INDEX IF NOT EXISTS idx_platform_payments_invoice ON platform_payments(invoice_id);

CREATE TABLE IF NOT EXISTS licenses (
    id              TEXT PRIMARY KEY,
    business_id     TEXT NOT NULL REFERENCES businesses(id) ON DELETE CASCADE,
    plan_id         TEXT NOT NULL REFERENCES subscription_plans(id),
    subscription_id TEXT,
    claims_json     JSONB NOT NULL,
    signature       TEXT NOT NULL,
    issued_at       TIMESTAMPTZ NOT NULL,
    expires_at      TIMESTAMPTZ,
    status          TEXT NOT NULL CHECK (status IN ('active','expired','revoked','suspended')),
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    -- A licence cannot attach to another business's subscription.
    FOREIGN KEY (subscription_id, business_id)
        REFERENCES subscriptions(id, business_id)
);
CREATE INDEX IF NOT EXISTS idx_licenses_business ON licenses(business_id);
-- At most one active licence per business.
CREATE UNIQUE INDEX IF NOT EXISTS idx_licenses_one_active
    ON licenses(business_id) WHERE status = 'active';

CREATE TABLE IF NOT EXISTS registered_routers (
    id              TEXT PRIMARY KEY,
    business_id     TEXT NOT NULL REFERENCES businesses(id) ON DELETE CASCADE,
    installation_id TEXT NOT NULL UNIQUE,
    name            TEXT NOT NULL,
    version         TEXT,
    token_hash      TEXT NOT NULL,
    last_seen_at    TIMESTAMPTZ,
    status          TEXT NOT NULL DEFAULT 'active'
                    CHECK (status IN ('active','offline','removed')),
    metrics_json    JSONB,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_routers_business ON registered_routers(business_id);

CREATE TABLE IF NOT EXISTS sms_wallets (
    business_id TEXT PRIMARY KEY REFERENCES businesses(id) ON DELETE CASCADE,
    credits     INTEGER NOT NULL DEFAULT 0 CHECK (credits >= 0),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS sms_transactions (
    id          TEXT PRIMARY KEY,
    business_id TEXT NOT NULL REFERENCES businesses(id) ON DELETE CASCADE,
    kind        TEXT NOT NULL CHECK (kind IN ('purchase','usage','grant','adjustment')),
    credits     INTEGER NOT NULL,
    price_cents BIGINT NOT NULL DEFAULT 0,
    note        TEXT,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_sms_tx_business ON sms_transactions(business_id);

CREATE TABLE IF NOT EXISTS software_releases (
    id           TEXT PRIMARY KEY,
    version      TEXT NOT NULL,
    channel      TEXT NOT NULL CHECK (channel IN ('stable','beta','nightly')),
    notes        TEXT,
    manifest_url TEXT,
    published_at TIMESTAMPTZ,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS support_tickets (
    id          TEXT PRIMARY KEY,
    business_id TEXT NOT NULL REFERENCES businesses(id) ON DELETE CASCADE,
    subject     TEXT NOT NULL,
    body        TEXT NOT NULL,
    status      TEXT NOT NULL DEFAULT 'open'
                CHECK (status IN ('open','pending','resolved','closed')),
    created_by  TEXT NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_tickets_business ON support_tickets(business_id);

CREATE TABLE IF NOT EXISTS audit_log (
    id          TEXT PRIMARY KEY,
    business_id TEXT,
    actor_id    TEXT,
    actor_name  TEXT NOT NULL,
    role        TEXT NOT NULL,
    action      TEXT NOT NULL,
    target      TEXT,
    detail      TEXT,
    ip          TEXT,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_audit_business ON audit_log(business_id);
CREATE INDEX IF NOT EXISTS idx_audit_action ON audit_log(action);

CREATE TABLE IF NOT EXISTS settings (
    key        TEXT PRIMARY KEY,
    value      TEXT NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- ---------------------------------------------------------------------------
-- Row-level security
-- ---------------------------------------------------------------------------

DO $$
DECLARE
    tbl TEXT;
BEGIN
    FOREACH tbl IN ARRAY ARRAY[
        'subscriptions', 'platform_invoices', 'platform_payments', 'licenses',
        'registered_routers', 'sms_wallets', 'sms_transactions',
        'support_tickets', 'users', 'sessions'
    ] LOOP
        EXECUTE format('DROP POLICY IF EXISTS business_isolation ON %I', tbl);
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', tbl);
        EXECUTE format('ALTER TABLE %I FORCE ROW LEVEL SECURITY', tbl);
        EXECUTE format($f$
            CREATE POLICY business_isolation ON %I
                USING (business_id = NULLIF(current_setting('netcore.business_id', true), ''))
                WITH CHECK (business_id = NULLIF(current_setting('netcore.business_id', true), ''))
        $f$, tbl);
    END LOOP;
END
$$;

-- The tenant table itself is scoped too: a business session sees only its own
-- row. Platform staff connect with a BYPASSRLS role.
ALTER TABLE businesses ENABLE ROW LEVEL SECURITY;
ALTER TABLE businesses FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS business_isolation ON businesses;
CREATE POLICY business_isolation ON businesses
    USING (id = NULLIF(current_setting('netcore.business_id', true), ''))
    WITH CHECK (id = NULLIF(current_setting('netcore.business_id', true), ''));

-- Platform staff connect with a BYPASSRLS role, so no policy is needed to
-- reveal `business_id IS NULL` rows here. An app session, scoped or not, never
-- sees platform accounts.

-- Auditing: a scoped session sees its own rows; an unscoped app session sees
-- none. Platform rows are visible only to the BYPASSRLS role.
ALTER TABLE audit_log ENABLE ROW LEVEL SECURITY;
ALTER TABLE audit_log FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS audit_scope ON audit_log;
CREATE POLICY audit_scope ON audit_log
    USING (business_id = NULLIF(current_setting('netcore.business_id', true), ''));

INSERT INTO schema_migrations(version) VALUES (1)
ON CONFLICT (version) DO NOTHING;

INSERT INTO settings(key, value) VALUES ('platform_currency', 'KES')
ON CONFLICT (key) DO NOTHING;

COMMIT;
