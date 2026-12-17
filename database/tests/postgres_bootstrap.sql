-- Roles and grants for the PostgreSQL deployment target.
--
-- Run AFTER 0001_init.postgres.sql and 0002_auth_functions.postgres.sql, as a
-- superuser, on the target database. The service logs in as netcore_app;
-- platform operations use netcore_platform, which bypasses row-level security;
-- the authentication functions are SECURITY DEFINER owned by netcore_auth, a
-- NOLOGIN role that bypasses row-level security for those functions only.
--
-- This file is a development bootstrap. In production, give the login roles
-- passwords or certificate auth and keep the credentials out of the repo.

\set ON_ERROR_STOP on

DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'netcore_app') THEN
        CREATE ROLE netcore_app NOLOGIN;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'netcore_platform') THEN
        CREATE ROLE netcore_platform NOLOGIN BYPASSRLS;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'netcore_auth') THEN
        CREATE ROLE netcore_auth NOLOGIN BYPASSRLS;
    END IF;
END
$$;

GRANT USAGE ON SCHEMA public TO netcore_app, netcore_platform, netcore_auth;
GRANT SELECT, INSERT, UPDATE, DELETE
    ON ALL TABLES IN SCHEMA public TO netcore_app, netcore_platform;

-- The auth definer role needs only the columns those functions touch:
-- users and sessions. It cannot log in and serves no request directly.
GRANT SELECT ON users, sessions TO netcore_auth;
GRANT INSERT ON sessions TO netcore_auth;
GRANT UPDATE ON users, sessions TO netcore_auth;

-- The service holds two connections and assumes the tenant role on the
-- second one. Membership runs platform -> app only: platform staff can drop
-- to the row-level-security role, and netcore_app can never become
-- netcore_platform. Granting this widens no privilege.
GRANT netcore_app TO netcore_platform;

-- The authentication functions were created by the migration role. Hand them
-- to netcore_auth so their SECURITY DEFINER body bypasses row-level security
-- while the caller stays netcore_app, then expose EXECUTE only to that role.
ALTER FUNCTION netcore_authenticate(text) OWNER TO netcore_auth;
ALTER FUNCTION netcore_user_by_id(text) OWNER TO netcore_auth;
ALTER FUNCTION netcore_login_lookup(text) OWNER TO netcore_auth;
ALTER FUNCTION netcore_create_session(text, text, text, text, bigint, text) OWNER TO netcore_auth;
ALTER FUNCTION netcore_touch_login(text) OWNER TO netcore_auth;
ALTER FUNCTION netcore_revoke_session(text) OWNER TO netcore_auth;
ALTER FUNCTION netcore_password_hash(text) OWNER TO netcore_auth;
ALTER FUNCTION netcore_change_password(text, text, text) OWNER TO netcore_auth;

REVOKE ALL ON FUNCTION
    netcore_authenticate(text),
    netcore_user_by_id(text),
    netcore_login_lookup(text),
    netcore_create_session(text, text, text, text, bigint, text),
    netcore_touch_login(text),
    netcore_revoke_session(text),
    netcore_password_hash(text),
    netcore_change_password(text, text, text)
FROM PUBLIC;

GRANT EXECUTE ON FUNCTION
    netcore_authenticate(text),
    netcore_user_by_id(text),
    netcore_login_lookup(text),
    netcore_create_session(text, text, text, text, bigint, text),
    netcore_touch_login(text),
    netcore_revoke_session(text),
    netcore_password_hash(text),
    netcore_change_password(text, text, text)
TO netcore_app;
