-- NetCore OS router database — initial schema.
-- SQLite 3, WAL, foreign keys ON.
-- All timestamps are RFC 3339 UTC strings unless the column ends in _ts
-- (Unix seconds) for session expiry.

CREATE TABLE IF NOT EXISTS schema_migrations (
    version     INTEGER PRIMARY KEY,
    applied_at  TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS users (
    id             TEXT PRIMARY KEY,
    username       TEXT NOT NULL UNIQUE,
    password_hash  TEXT NOT NULL,
    role           TEXT NOT NULL CHECK (role IN (
                       'platform_owner','platform_support','business_owner',
                       'business_admin','network_technician','finance_officer',
                       'read_only','router_admin')),
    active         INTEGER NOT NULL DEFAULT 1 CHECK (active IN (0,1)),
    mfa_secret     TEXT,
    created_at     TEXT NOT NULL,
    last_login_at  TEXT
);

CREATE TABLE IF NOT EXISTS sessions (
    id          TEXT PRIMARY KEY,
    user_id     TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    token_hash  TEXT NOT NULL UNIQUE,
    expires_at  INTEGER NOT NULL,
    revoked     INTEGER NOT NULL DEFAULT 0 CHECK (revoked IN (0,1)),
    created_at  TEXT NOT NULL,
    ip          TEXT
);
CREATE INDEX IF NOT EXISTS idx_sessions_user ON sessions(user_id);
CREATE INDEX IF NOT EXISTS idx_sessions_expiry ON sessions(expires_at);

CREATE TABLE IF NOT EXISTS settings (
    key         TEXT PRIMARY KEY,
    value       TEXT NOT NULL,
    updated_at  TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS audit_log (
    id          TEXT PRIMARY KEY,
    tenant_id   TEXT NOT NULL DEFAULT 'local',
    actor_id    TEXT,
    actor_name  TEXT NOT NULL,
    role        TEXT NOT NULL,
    action      TEXT NOT NULL,
    target      TEXT,
    detail      TEXT,
    ip          TEXT,
    created_at  TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_audit_created ON audit_log(created_at DESC);
CREATE INDEX IF NOT EXISTS idx_audit_actor ON audit_log(actor_id);

-- ---------------------------------------------------------------------------
-- Customers and service
-- ---------------------------------------------------------------------------

CREATE TABLE IF NOT EXISTS customers (
    id                TEXT PRIMARY KEY,
    tenant_id         TEXT NOT NULL DEFAULT 'local',
    account_number    TEXT NOT NULL,
    full_name         TEXT NOT NULL,
    phone             TEXT NOT NULL,
    email             TEXT,
    address           TEXT,
    gps               TEXT,
    installation_date TEXT,
    status            TEXT NOT NULL DEFAULT 'active'
                      CHECK (status IN ('active','suspended','closed','pending')),
    notes             TEXT,
    created_at        TEXT NOT NULL,
    UNIQUE (tenant_id, account_number)
);
CREATE INDEX IF NOT EXISTS idx_customers_tenant ON customers(tenant_id);
CREATE INDEX IF NOT EXISTS idx_customers_phone ON customers(tenant_id, phone);

CREATE TABLE IF NOT EXISTS internet_packages (
    id             TEXT PRIMARY KEY,
    tenant_id      TEXT NOT NULL DEFAULT 'local',
    name           TEXT NOT NULL,
    kind           TEXT NOT NULL CHECK (kind IN ('hotspot','pppoe','static')),
    price_cents    INTEGER NOT NULL CHECK (price_cents >= 0),
    currency       TEXT NOT NULL DEFAULT 'KES',
    period_days    INTEGER NOT NULL CHECK (period_days >= 1),
    data_cap_mb    INTEGER CHECK (data_cap_mb IS NULL OR data_cap_mb >= 0),
    down_kbps      INTEGER NOT NULL CHECK (down_kbps > 0),
    up_kbps        INTEGER NOT NULL CHECK (up_kbps > 0),
    grace_days     INTEGER NOT NULL DEFAULT 3 CHECK (grace_days >= 0),
    active         INTEGER NOT NULL DEFAULT 1 CHECK (active IN (0,1)),
    created_at     TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_packages_tenant ON internet_packages(tenant_id);

CREATE TABLE IF NOT EXISTS subscriptions (
    id                   TEXT PRIMARY KEY,
    tenant_id            TEXT NOT NULL DEFAULT 'local',
    customer_id          TEXT NOT NULL REFERENCES customers(id) ON DELETE CASCADE,
    package_id           TEXT NOT NULL REFERENCES internet_packages(id),
    state                TEXT NOT NULL CHECK (state IN (
                            'pending','active','grace','suspended','expired','cancelled')),
    current_period_start TEXT NOT NULL,
    current_period_end   TEXT NOT NULL,
    grace_days           INTEGER NOT NULL DEFAULT 3,
    auto_renew           INTEGER NOT NULL DEFAULT 1 CHECK (auto_renew IN (0,1)),
    created_at           TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_subs_customer ON subscriptions(customer_id);
CREATE INDEX IF NOT EXISTS idx_subs_state ON subscriptions(tenant_id, state);

-- ---------------------------------------------------------------------------
-- Billing
-- ---------------------------------------------------------------------------

CREATE TABLE IF NOT EXISTS invoices (
    id                TEXT PRIMARY KEY,
    tenant_id         TEXT NOT NULL DEFAULT 'local',
    customer_id       TEXT NOT NULL REFERENCES customers(id),
    subscription_id   TEXT REFERENCES subscriptions(id),
    number            TEXT NOT NULL,
    currency          TEXT NOT NULL DEFAULT 'KES',
    status            TEXT NOT NULL CHECK (status IN (
                        'draft','issued','partially_paid','paid','overdue','void')),
    issue_date        TEXT NOT NULL,
    due_date          TEXT NOT NULL,
    amount_paid_cents INTEGER NOT NULL DEFAULT 0 CHECK (amount_paid_cents >= 0),
    notes             TEXT,
    created_at        TEXT NOT NULL,
    UNIQUE (tenant_id, number)
);
CREATE INDEX IF NOT EXISTS idx_invoices_customer ON invoices(customer_id);
CREATE INDEX IF NOT EXISTS idx_invoices_status ON invoices(tenant_id, status);

CREATE TABLE IF NOT EXISTS invoice_lines (
    id              TEXT PRIMARY KEY,
    invoice_id      TEXT NOT NULL REFERENCES invoices(id) ON DELETE CASCADE,
    description     TEXT NOT NULL,
    quantity        INTEGER NOT NULL CHECK (quantity > 0),
    unit_price_cents INTEGER NOT NULL CHECK (unit_price_cents >= 0)
);
CREATE INDEX IF NOT EXISTS idx_invoice_lines_invoice ON invoice_lines(invoice_id);

CREATE TABLE IF NOT EXISTS payments (
    id              TEXT PRIMARY KEY,
    tenant_id       TEXT NOT NULL DEFAULT 'local',
    invoice_id      TEXT NOT NULL REFERENCES invoices(id),
    amount_cents    INTEGER NOT NULL CHECK (amount_cents > 0),
    method          TEXT NOT NULL CHECK (method IN (
                      'mpesa_stk','mpesa_manual','paywave','cash','bank_transfer','refund')),
    status          TEXT NOT NULL CHECK (status IN ('pending','confirmed','failed','refunded')),
    gateway         TEXT,
    external_ref    TEXT,
    idempotency_key TEXT NOT NULL,
    paid_at         TEXT NOT NULL,
    receipt_number  TEXT NOT NULL,
    created_by      TEXT,
    created_at      TEXT NOT NULL,
    UNIQUE (tenant_id, idempotency_key),
    UNIQUE (tenant_id, gateway, external_ref)
);
CREATE INDEX IF NOT EXISTS idx_payments_invoice ON payments(invoice_id);
CREATE INDEX IF NOT EXISTS idx_payments_paid ON payments(tenant_id, paid_at);

CREATE TABLE IF NOT EXISTS expenses (
    id           TEXT PRIMARY KEY,
    tenant_id    TEXT NOT NULL DEFAULT 'local',
    category     TEXT NOT NULL,
    description  TEXT NOT NULL,
    amount_cents INTEGER NOT NULL CHECK (amount_cents > 0),
    spent_on     TEXT NOT NULL,
    created_by   TEXT,
    created_at   TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_expenses_date ON expenses(tenant_id, spent_on);

-- ---------------------------------------------------------------------------
-- Hotspot
-- ---------------------------------------------------------------------------

CREATE TABLE IF NOT EXISTS hotspot_users (
    id             TEXT PRIMARY KEY,
    tenant_id      TEXT NOT NULL DEFAULT 'local',
    customer_id    TEXT REFERENCES customers(id),
    username       TEXT NOT NULL,
    password_hash  TEXT NOT NULL,
    package_id     TEXT NOT NULL REFERENCES internet_packages(id),
    status         TEXT NOT NULL DEFAULT 'active'
                   CHECK (status IN ('active','suspended','expired')),
    data_used_mb   INTEGER NOT NULL DEFAULT 0,
    expires_at     TEXT,
    created_at     TEXT NOT NULL,
    UNIQUE (tenant_id, username)
);

CREATE TABLE IF NOT EXISTS hotspot_vouchers (
    id           TEXT PRIMARY KEY,
    tenant_id    TEXT NOT NULL DEFAULT 'local',
    code         TEXT NOT NULL,
    package_id   TEXT NOT NULL REFERENCES internet_packages(id),
    batch_id     TEXT NOT NULL,
    state        TEXT NOT NULL DEFAULT 'unused'
                 CHECK (state IN ('unused','active','used','expired','void')),
    valid_from   TEXT NOT NULL,
    valid_until  TEXT,
    used_by      TEXT REFERENCES hotspot_users(id),
    created_at   TEXT NOT NULL,
    UNIQUE (tenant_id, code)
);
CREATE INDEX IF NOT EXISTS idx_vouchers_batch ON hotspot_vouchers(tenant_id, batch_id);

CREATE TABLE IF NOT EXISTS hotspot_sessions (
    id               TEXT PRIMARY KEY,
    tenant_id        TEXT NOT NULL DEFAULT 'local',
    hotspot_user_id  TEXT NOT NULL REFERENCES hotspot_users(id) ON DELETE CASCADE,
    acct_session_id  TEXT UNIQUE,
    ip_address       TEXT,
    mac              TEXT,
    started_at       TEXT NOT NULL,
    ended_at         TEXT,
    bytes_in         INTEGER NOT NULL DEFAULT 0,
    bytes_out        INTEGER NOT NULL DEFAULT 0,
    terminate_cause  TEXT
);
CREATE INDEX IF NOT EXISTS idx_hotspot_sessions_user ON hotspot_sessions(hotspot_user_id);
CREATE INDEX IF NOT EXISTS idx_hotspot_sessions_open ON hotspot_sessions(tenant_id, ended_at);

-- ---------------------------------------------------------------------------
-- PPPoE
-- ---------------------------------------------------------------------------

CREATE TABLE IF NOT EXISTS pppoe_users (
    id            TEXT PRIMARY KEY,
    tenant_id     TEXT NOT NULL DEFAULT 'local',
    customer_id   TEXT REFERENCES customers(id),
    username      TEXT NOT NULL,
    password_hash TEXT NOT NULL,
    package_id    TEXT NOT NULL REFERENCES internet_packages(id),
    static_ip     TEXT,
    status        TEXT NOT NULL DEFAULT 'active'
                  CHECK (status IN ('active','suspended','expired')),
    created_at    TEXT NOT NULL,
    UNIQUE (tenant_id, username)
);

CREATE TABLE IF NOT EXISTS pppoe_sessions (
    id              TEXT PRIMARY KEY,
    tenant_id       TEXT NOT NULL DEFAULT 'local',
    pppoe_user_id   TEXT NOT NULL REFERENCES pppoe_users(id) ON DELETE CASCADE,
    acct_session_id TEXT UNIQUE,
    ip_address      TEXT,
    started_at      TEXT NOT NULL,
    ended_at        TEXT,
    bytes_in        INTEGER NOT NULL DEFAULT 0,
    bytes_out       INTEGER NOT NULL DEFAULT 0,
    terminate_cause TEXT
);
CREATE INDEX IF NOT EXISTS idx_pppoe_sessions_user ON pppoe_sessions(pppoe_user_id);

-- ---------------------------------------------------------------------------
-- Shaping, SMS, misc
-- ---------------------------------------------------------------------------

CREATE TABLE IF NOT EXISTS bandwidth_profiles (
    id          TEXT PRIMARY KEY,
    tenant_id   TEXT NOT NULL DEFAULT 'local',
    name        TEXT NOT NULL,
    down_kbps   INTEGER NOT NULL CHECK (down_kbps > 0),
    up_kbps     INTEGER NOT NULL CHECK (up_kbps > 0),
    priority    INTEGER NOT NULL DEFAULT 1,
    created_at  TEXT NOT NULL,
    UNIQUE (tenant_id, name)
);

CREATE TABLE IF NOT EXISTS sms_wallets (
    tenant_id        TEXT PRIMARY KEY,
    credits          INTEGER NOT NULL DEFAULT 0 CHECK (credits >= 0),
    low_balance_at   INTEGER NOT NULL DEFAULT 10,
    updated_at       TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS sms_messages (
    id            TEXT PRIMARY KEY,
    tenant_id     TEXT NOT NULL DEFAULT 'local',
    to_number     TEXT NOT NULL,
    body          TEXT NOT NULL,
    kind          TEXT NOT NULL,
    status        TEXT NOT NULL CHECK (status IN ('queued','sent','failed','delivered')),
    provider_ref  TEXT,
    cost_credits  INTEGER NOT NULL DEFAULT 0,
    created_at    TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_sms_created ON sms_messages(tenant_id, created_at);

CREATE TABLE IF NOT EXISTS update_history (
    id            TEXT PRIMARY KEY,
    version       TEXT NOT NULL,
    channel       TEXT NOT NULL,
    status        TEXT NOT NULL CHECK (status IN ('downloaded','verified','installed','failed','rolled_back')),
    detail        TEXT,
    created_at    TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS recovery_points (
    id           TEXT PRIMARY KEY,
    reason       TEXT NOT NULL,
    archive_path TEXT NOT NULL,
    sha256       TEXT NOT NULL,
    created_at   TEXT NOT NULL
);

INSERT OR IGNORE INTO schema_migrations(version, applied_at)
VALUES (1, strftime('%Y-%m-%dT%H:%M:%SZ','now'));

INSERT OR IGNORE INTO settings(key, value, updated_at)
VALUES ('edition', 'community', strftime('%Y-%m-%dT%H:%M:%SZ','now'));
