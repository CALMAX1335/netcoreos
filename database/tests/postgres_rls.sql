-- NetCore Central — PostgreSQL row-level security proof.
--
-- Run against a database that has 0001_init.postgres.sql and
-- postgres_bootstrap.sql applied. Connect as a superuser: the script uses
-- SET ROLE to switch between the two service roles.
--
-- Every assertion is made by the database, not by the caller. A failure
-- raises an exception and ON_ERROR_STOP makes psql exit non-zero. The whole
-- run is rolled back, so the database is left empty.

\set ON_ERROR_STOP on

BEGIN;

-- ---------------------------------------------------------------------------
-- Seed with the platform role, which bypasses RLS.
-- ---------------------------------------------------------------------------
SET ROLE netcore_platform;

INSERT INTO businesses (id, name, business_type, country, contact_person, email, phone)
VALUES
    ('biz-a', 'Alpha ISP', 'isp', 'KE', 'Alice', 'alice@example.test', '254700000001'),
    ('biz-b', 'Beta ISP',  'isp', 'KE', 'Bob',   'bob@example.test',   '254700000002');

INSERT INTO users (id, business_id, username, password_hash, role)
VALUES
    ('usr-platform', NULL,    'owner', 'not-a-real-hash', 'platform_owner'),
    ('usr-a',        'biz-a', 'alice', 'not-a-real-hash', 'business_owner'),
    ('usr-b',        'biz-b', 'bob',   'not-a-real-hash', 'business_owner');

INSERT INTO sessions (id, business_id, user_id, token_hash, expires_at)
VALUES
    ('ses-platform', NULL,    'usr-platform', 'hash-platform', 9999999999),
    ('ses-a',        'biz-a', 'usr-a',        'hash-a',        9999999999),
    ('ses-b',        'biz-b', 'usr-b',        'hash-b',        9999999999);

INSERT INTO platform_invoices
    (id, business_id, number, amount_cents, status, issue_date, due_date, paid_cents)
VALUES
    ('inv-a', 'biz-a', 'PCI-1', 5000, 'issued', current_date, current_date + 7, 0),
    ('inv-b', 'biz-b', 'PCI-2', 7000, 'issued', current_date, current_date + 7, 0);

INSERT INTO subscription_plans (id, name, edition)
VALUES ('plan-1', 'Professional', 'professional');

INSERT INTO subscriptions
    (id, business_id, plan_id, status, billing_period, started_at, current_period_end)
VALUES
    ('sub-a', 'biz-a', 'plan-1', 'active', 'monthly', now(), now() + interval '30 days'),
    ('sub-b', 'biz-b', 'plan-1', 'active', 'monthly', now(), now() + interval '30 days');

INSERT INTO licenses
    (id, business_id, plan_id, subscription_id, claims_json, signature, issued_at, status)
VALUES
    ('lic-a', 'biz-a', 'plan-1', 'sub-a', '{}'::jsonb, 'sig-a', now(), 'active'),
    ('lic-b', 'biz-b', 'plan-1', 'sub-b', '{}'::jsonb, 'sig-b', now(), 'active');

-- The same idempotency key is legal in two businesses and must be refused
-- twice inside one business.
INSERT INTO platform_payments
    (id, business_id, invoice_id, amount_cents, method, status, idempotency_key, paid_at, receipt_number)
VALUES
    ('pay-a1', 'biz-a', 'inv-a', 1000, 'cash', 'confirmed', 'shared-key', now(), 'PCR-1'),
    ('pay-b1', 'biz-b', 'inv-b', 2000, 'cash', 'confirmed', 'shared-key', now(), 'PCR-2');

INSERT INTO audit_log (id, business_id, actor_id, actor_name, role, action)
VALUES
    ('aud-platform', NULL,    NULL,    'owner', 'platform_owner', 'license.issued'),
    ('aud-a',        'biz-a', 'usr-a', 'alice', 'business_owner', 'invoice.create'),
    ('aud-b',        'biz-b', 'usr-b', 'bob',   'business_owner', 'invoice.create');

RESET ROLE;

-- ---------------------------------------------------------------------------
-- Tenant A: reads are scoped, writes outside the scope are refused.
-- ---------------------------------------------------------------------------
SET ROLE netcore_app;
DO $$ BEGIN PERFORM set_config('netcore.business_id', 'biz-a', false); END $$;

DO $$
DECLARE
    n integer;
BEGIN
    SELECT count(*) INTO n FROM businesses;
    IF n <> 1 THEN RAISE EXCEPTION 'A sees % businesses, expected 1', n; END IF;

    SELECT count(*) INTO n FROM platform_invoices;
    IF n <> 1 THEN RAISE EXCEPTION 'A sees % invoices, expected 1', n; END IF;

    SELECT count(*) INTO n FROM platform_payments;
    IF n <> 1 THEN RAISE EXCEPTION 'A sees % payments, expected 1', n; END IF;

    SELECT count(*) INTO n FROM users;
    IF n <> 1 THEN RAISE EXCEPTION 'A sees % users, expected 1', n; END IF;

    SELECT count(*) INTO n FROM sessions;
    IF n <> 1 THEN RAISE EXCEPTION 'A sees % sessions, expected 1', n; END IF;

    SELECT count(*) INTO n FROM licenses;
    IF n <> 1 THEN RAISE EXCEPTION 'A sees % licences, expected 1', n; END IF;

    SELECT count(*) INTO n FROM audit_log;
    IF n <> 1 THEN RAISE EXCEPTION 'A sees % audit rows, expected 1', n; END IF;

    SELECT count(*) INTO n FROM audit_log WHERE business_id IS NULL;
    IF n <> 0 THEN RAISE EXCEPTION 'A sees % platform audit rows, expected 0', n; END IF;
END
$$;

-- Reading B's row by primary key must also yield nothing.
DO $$
DECLARE
    n integer;
BEGIN
    SELECT count(*) INTO n FROM platform_invoices WHERE id = 'inv-b';
    IF n <> 0 THEN RAISE EXCEPTION 'A can read B''s invoice by id'; END IF;
END
$$;

-- A can insert for itself and update its own row.
INSERT INTO platform_invoices
    (id, business_id, number, amount_cents, status, issue_date, due_date, paid_cents)
VALUES
    ('inv-a2', 'biz-a', 'PCI-3', 300, 'issued', current_date, current_date + 7, 0);

DO $$
DECLARE
    n integer;
BEGIN
    UPDATE platform_invoices SET paid_cents = 100 WHERE id = 'inv-a';
    GET DIAGNOSTICS n = ROW_COUNT;
    IF n <> 1 THEN RAISE EXCEPTION 'A updated % of its own rows, expected 1', n; END IF;

    UPDATE platform_invoices SET paid_cents = 100 WHERE id = 'inv-b';
    GET DIAGNOSTICS n = ROW_COUNT;
    IF n <> 0 THEN RAISE EXCEPTION 'A updated % of B''s rows', n; END IF;
END
$$;

-- Inserting a row for B under A's scope violates WITH CHECK.
DO $$
BEGIN
    BEGIN
        INSERT INTO platform_invoices
            (id, business_id, number, amount_cents, status, issue_date, due_date, paid_cents)
        VALUES
            ('inv-a3', 'biz-b', 'PCI-4', 100, 'issued', current_date, current_date + 7, 0);
        RAISE EXCEPTION 'A inserted an invoice for B';
    EXCEPTION WHEN insufficient_privilege THEN
        NULL; -- expected: new row violates row-level security policy
    END;
END
$$;

-- A duplicate idempotency key inside the same business is refused.
DO $$
BEGIN
    BEGIN
        INSERT INTO platform_payments
            (id, business_id, invoice_id, amount_cents, method, status, idempotency_key, paid_at, receipt_number)
        VALUES
            ('pay-a2', 'biz-a', 'inv-a', 500, 'cash', 'confirmed', 'shared-key', now(), 'PCR-3');
        RAISE EXCEPTION 'duplicate idempotency key accepted inside business A';
    EXCEPTION WHEN unique_violation THEN
        NULL; -- expected
    END;
END
$$;

-- A licence owned by A cannot attach to B's subscription. An expired status
-- avoids the one-active-licence index so the composite foreign key is what
-- fails.
DO $$
BEGIN
    BEGIN
        INSERT INTO licenses
            (id, business_id, plan_id, subscription_id, claims_json, signature, issued_at, status)
        VALUES
            ('lic-a-cross', 'biz-a', 'plan-1', 'sub-b', '{}'::jsonb, 'sig-x', now(), 'expired');
        RAISE EXCEPTION 'A attached a licence to B''s subscription';
    EXCEPTION WHEN foreign_key_violation THEN
        NULL; -- expected
    END;
END
$$;

-- One active licence per business.
DO $$
BEGIN
    BEGIN
        INSERT INTO licenses
            (id, business_id, plan_id, subscription_id, claims_json, signature, issued_at, status)
        VALUES
            ('lic-a2', 'biz-a', 'plan-1', 'sub-a', '{}'::jsonb, 'sig-y', now(), 'active');
        RAISE EXCEPTION 'a second active licence was accepted for business A';
    EXCEPTION WHEN unique_violation THEN
        NULL; -- expected
    END;
END
$$;

-- ---------------------------------------------------------------------------
-- Tenant B: the same idempotency key is valid here; a payment cannot point
-- at A's invoice even though B owns the new row.
-- ---------------------------------------------------------------------------
DO $$ BEGIN PERFORM set_config('netcore.business_id', 'biz-b', false); END $$;

DO $$
DECLARE
    n integer;
BEGIN
    SELECT count(*) INTO n FROM platform_invoices;
    IF n <> 1 THEN RAISE EXCEPTION 'B sees % invoices, expected 1', n; END IF;

    SELECT count(*) INTO n FROM platform_invoices WHERE id = 'inv-a';
    IF n <> 0 THEN RAISE EXCEPTION 'B can read A''s invoice by id'; END IF;

    -- A different key, so this insert proves normal operation under B's scope.
    INSERT INTO platform_payments
        (id, business_id, invoice_id, amount_cents, method, status, idempotency_key, paid_at, receipt_number)
    VALUES
        ('pay-b2', 'biz-b', 'inv-b', 300, 'cash', 'confirmed', 'b-only-key', now(), 'PCR-4');
END
$$;

DO $$
BEGIN
    BEGIN
        -- B's scope passes WITH CHECK, but the composite foreign key finds no
        -- (inv-a, biz-b) invoice.
        INSERT INTO platform_payments
            (id, business_id, invoice_id, amount_cents, method, status, idempotency_key, paid_at, receipt_number)
        VALUES
            ('pay-b3', 'biz-b', 'inv-a', 100, 'cash', 'confirmed', 'cross-tenant-key', now(), 'PCR-5');
        RAISE EXCEPTION 'B recorded a payment against A''s invoice';
    EXCEPTION WHEN foreign_key_violation THEN
        NULL; -- expected
    END;
END
$$;

-- ---------------------------------------------------------------------------
-- No scope: an app session sees nothing at all, including platform users and
-- platform audit rows.
-- ---------------------------------------------------------------------------
DO $$ BEGIN PERFORM set_config('netcore.business_id', '', false); END $$;

DO $$
DECLARE
    n integer;
BEGIN
    SELECT count(*) INTO n FROM businesses;
    IF n <> 0 THEN RAISE EXCEPTION 'unscoped app sees % businesses', n; END IF;

    SELECT count(*) INTO n FROM platform_invoices;
    IF n <> 0 THEN RAISE EXCEPTION 'unscoped app sees % invoices', n; END IF;

    SELECT count(*) INTO n FROM users;
    IF n <> 0 THEN RAISE EXCEPTION 'unscoped app sees % users', n; END IF;

    SELECT count(*) INTO n FROM sessions;
    IF n <> 0 THEN RAISE EXCEPTION 'unscoped app sees % sessions', n; END IF;

    SELECT count(*) INTO n FROM audit_log;
    IF n <> 0 THEN RAISE EXCEPTION 'unscoped app sees % audit rows', n; END IF;
END
$$;

-- ---------------------------------------------------------------------------
-- Platform role: BYPASSRLS sees every tenant.
-- ---------------------------------------------------------------------------
RESET ROLE;
SET ROLE netcore_platform;

DO $$
DECLARE
    n integer;
BEGIN
    SELECT count(*) INTO n FROM businesses;
    IF n <> 2 THEN RAISE EXCEPTION 'platform sees % businesses, expected 2', n; END IF;

    SELECT count(*) INTO n FROM platform_invoices;
    IF n <> 3 THEN RAISE EXCEPTION 'platform sees % invoices, expected 3', n; END IF;

    SELECT count(*) INTO n FROM platform_payments;
    IF n <> 3 THEN RAISE EXCEPTION 'platform sees % payments, expected 3', n; END IF;

    SELECT count(*) INTO n FROM users;
    IF n <> 3 THEN RAISE EXCEPTION 'platform sees % users, expected 3', n; END IF;

    SELECT count(*) INTO n FROM sessions;
    IF n <> 3 THEN RAISE EXCEPTION 'platform sees % sessions, expected 3', n; END IF;

    SELECT count(*) INTO n FROM licenses;
    IF n <> 2 THEN RAISE EXCEPTION 'platform sees % licences, expected 2', n; END IF;

    SELECT count(*) INTO n FROM audit_log;
    IF n <> 3 THEN RAISE EXCEPTION 'platform sees % audit rows, expected 3', n; END IF;
END
$$;

RESET ROLE;
ROLLBACK;
