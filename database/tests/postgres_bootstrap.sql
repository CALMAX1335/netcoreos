-- Roles and grants for the PostgreSQL deployment target.
--
-- Run AFTER 0001_init.postgres.sql, as a superuser, on the target database.
-- The service logs in as netcore_app; platform operations use
-- netcore_platform, which bypasses row-level security.
--
-- This file is a development bootstrap. In production, give both roles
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
END
$$;

GRANT USAGE ON SCHEMA public TO netcore_app, netcore_platform;
GRANT SELECT, INSERT, UPDATE, DELETE
    ON ALL TABLES IN SCHEMA public TO netcore_app, netcore_platform;

-- The service holds two connections and assumes the tenant role on the
-- second one. Membership runs platform -> app only: platform staff can drop
-- to the row-level-security role, and netcore_app can never become
-- netcore_platform. Granting this widens no privilege.
GRANT netcore_app TO netcore_platform;
