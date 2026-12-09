-- NetCore Central — platform schema.
-- The deployed target is PostgreSQL (see 0001_init.postgres.sql, which also
-- carries the row-level security policies). That file is not yet wired: the
-- netcore-central 1.0.0 binary speaks SQLite only, and this SQLite form is the
-- schema it applies and tests against.
-- Every business-scoped table carries business_id and every query in the
-- platform layer filters on it. Cross-tenant access tests live in
-- backend/crates/netcore-central/src/state.rs.

CREATE TABLE IF NOT EXISTS schema_migrations (
    version INTEGER PRIMARY KEY,
    applied_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS users (
    id            TEXT PRIMARY KEY,
    business_id   TEXT,
    username      TEXT NOT NULL,
    password_hash TEXT NOT NULL,
    role          TEXT NOT NULL CHECK (role IN (
                      'platform_owner','platform_support','business_owner',
                      'business_admin','network_technician','finance_officer','read_only')),
    active        INTEGER NOT NULL DEFAULT 1 CHECK (active IN (0,1)),
    mfa_secret    TEXT,
    created_at    TEXT NOT NULL,
    last_login_at TEXT,
    UNIQUE (username)
);
CREATE INDEX IF NOT EXISTS idx_users_business ON users(business_id);

CREATE TABLE IF NOT EXISTS sessions (
    id         TEXT PRIMARY KEY,
    user_id    TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    token_hash TEXT NOT NULL UNIQUE,
    expires_at INTEGER NOT NULL,
    revoked    INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    ip         TEXT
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
    created_at     TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_businesses_status ON businesses(status);

CREATE TABLE IF NOT EXISTS subscription_plans (
    id                    TEXT PRIMARY KEY,
    name                  TEXT NOT NULL,
    edition               TEXT NOT NULL CHECK (edition IN ('community','professional','enterprise')),
    price_monthly_cents   INTEGER NOT NULL DEFAULT 0,
    price_quarterly_cents INTEGER NOT NULL DEFAULT 0,
    price_annual_cents    INTEGER NOT NULL DEFAULT 0,
    currency              TEXT NOT NULL DEFAULT 'KES',
    routers_max           INTEGER NOT NULL DEFAULT 1,
    admins_max            INTEGER NOT NULL DEFAULT 1,
    sms_included          INTEGER NOT NULL DEFAULT 0,
    features_json         TEXT NOT NULL DEFAULT '[]',
    support_level         TEXT NOT NULL DEFAULT 'standard',
    active                INTEGER NOT NULL DEFAULT 1,
    created_at            TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS subscriptions (
    id                 TEXT PRIMARY KEY,
    business_id        TEXT NOT NULL REFERENCES businesses(id) ON DELETE CASCADE,
    plan_id            TEXT NOT NULL REFERENCES subscription_plans(id),
    status             TEXT NOT NULL CHECK (status IN ('active','expired','suspended','cancelled')),
    billing_period     TEXT NOT NULL CHECK (billing_period IN ('monthly','quarterly','annual','lifetime')),
    started_at         TEXT NOT NULL,
    current_period_end TEXT NOT NULL,
    created_at         TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_subscriptions_business ON subscriptions(business_id);

CREATE TABLE IF NOT EXISTS platform_invoices (
    id          TEXT PRIMARY KEY,
    business_id TEXT NOT NULL REFERENCES businesses(id),
    number      TEXT NOT NULL UNIQUE,
    amount_cents INTEGER NOT NULL CHECK (amount_cents >= 0),
    currency    TEXT NOT NULL DEFAULT 'KES',
    status      TEXT NOT NULL CHECK (status IN ('issued','paid','overdue','void')),
    issue_date  TEXT NOT NULL,
    due_date    TEXT NOT NULL,
    paid_cents  INTEGER NOT NULL DEFAULT 0,
    created_at  TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_platform_invoices_business ON platform_invoices(business_id);

CREATE TABLE IF NOT EXISTS platform_payments (
    id              TEXT PRIMARY KEY,
    business_id     TEXT NOT NULL REFERENCES businesses(id),
    invoice_id      TEXT NOT NULL REFERENCES platform_invoices(id),
    amount_cents    INTEGER NOT NULL CHECK (amount_cents > 0),
    method          TEXT NOT NULL,
    status          TEXT NOT NULL CHECK (status IN ('pending','confirmed','failed','refunded')),
    gateway         TEXT,
    reference       TEXT,
    idempotency_key TEXT NOT NULL UNIQUE,
    paid_at         TEXT NOT NULL,
    receipt_number  TEXT NOT NULL,
    created_at      TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_platform_payments_business ON platform_payments(business_id);

CREATE TABLE IF NOT EXISTS licenses (
    id              TEXT PRIMARY KEY,
    business_id     TEXT NOT NULL REFERENCES businesses(id) ON DELETE CASCADE,
    plan_id         TEXT NOT NULL REFERENCES subscription_plans(id),
    subscription_id TEXT REFERENCES subscriptions(id),
    claims_json     TEXT NOT NULL,
    signature       TEXT NOT NULL,
    issued_at       TEXT NOT NULL,
    expires_at      TEXT,
    status          TEXT NOT NULL CHECK (status IN ('active','expired','revoked','suspended')),
    created_at      TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_licenses_business ON licenses(business_id);

CREATE TABLE IF NOT EXISTS registered_routers (
    id              TEXT PRIMARY KEY,
    business_id     TEXT NOT NULL REFERENCES businesses(id) ON DELETE CASCADE,
    installation_id TEXT NOT NULL,
    name            TEXT NOT NULL,
    version         TEXT,
    token_hash      TEXT NOT NULL,
    last_seen_at    TEXT,
    status          TEXT NOT NULL DEFAULT 'active'
                    CHECK (status IN ('active','offline','removed')),
    metrics_json    TEXT,
    created_at      TEXT NOT NULL,
    UNIQUE (installation_id)
);
CREATE INDEX IF NOT EXISTS idx_routers_business ON registered_routers(business_id);

CREATE TABLE IF NOT EXISTS sms_wallets (
    business_id TEXT PRIMARY KEY,
    credits     INTEGER NOT NULL DEFAULT 0 CHECK (credits >= 0),
    updated_at  TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS sms_transactions (
    id          TEXT PRIMARY KEY,
    business_id TEXT NOT NULL,
    kind        TEXT NOT NULL CHECK (kind IN ('purchase','usage','grant','adjustment')),
    credits     INTEGER NOT NULL,
    price_cents INTEGER NOT NULL DEFAULT 0,
    note        TEXT,
    created_at  TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_sms_tx_business ON sms_transactions(business_id);

CREATE TABLE IF NOT EXISTS software_releases (
    id           TEXT PRIMARY KEY,
    version      TEXT NOT NULL,
    channel      TEXT NOT NULL,
    notes        TEXT,
    manifest_url TEXT,
    published_at TEXT,
    created_at   TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS support_tickets (
    id          TEXT PRIMARY KEY,
    business_id TEXT NOT NULL REFERENCES businesses(id) ON DELETE CASCADE,
    subject     TEXT NOT NULL,
    body        TEXT NOT NULL,
    status      TEXT NOT NULL DEFAULT 'open'
                CHECK (status IN ('open','pending','resolved','closed')),
    created_by  TEXT NOT NULL,
    created_at  TEXT NOT NULL,
    updated_at  TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS audit_log (
    id         TEXT PRIMARY KEY,
    business_id TEXT,
    actor_id   TEXT,
    actor_name TEXT NOT NULL,
    role       TEXT NOT NULL,
    action     TEXT NOT NULL,
    target     TEXT,
    detail     TEXT,
    ip         TEXT,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_audit_business ON audit_log(business_id);

CREATE TABLE IF NOT EXISTS settings (
    key        TEXT PRIMARY KEY,
    value      TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

INSERT OR IGNORE INTO schema_migrations(version, applied_at)
VALUES (1, strftime('%Y-%m-%dT%H:%M:%SZ','now'));

INSERT OR IGNORE INTO settings(key, value, updated_at)
VALUES ('platform_currency', 'KES', strftime('%Y-%m-%dT%H:%M:%SZ','now'));
