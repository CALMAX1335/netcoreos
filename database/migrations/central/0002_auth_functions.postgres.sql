-- NetCore Central — authentication functions.
--
-- Authentication resolves a session before its tenant is known, so it cannot
-- run as netcore_app under row-level security: an unscoped netcore_app sees
-- zero rows in users and sessions. Instead of reading those tables on the
-- BYPASSRLS connection from application SQL, the service calls the narrow
-- SECURITY DEFINER functions below as netcore_app. They are owned by
-- netcore_auth (a NOLOGIN BYPASSRLS role created by postgres_bootstrap.sql),
-- return only the columns authentication needs, and are executable only by
-- netcore_app. PUBLIC keeps no EXECUTE privilege.
--
-- Apply after 0001_init.postgres.sql and before postgres_bootstrap.sql. The
-- bootstrap transfers ownership to netcore_auth, grants the table privileges
-- the function bodies use, and grants EXECUTE to netcore_app.

BEGIN;

CREATE OR REPLACE FUNCTION public.netcore_authenticate(p_token_hash text)
RETURNS TABLE (
    session_id text,
    user_id text,
    expires_at bigint,
    revoked boolean,
    username text,
    role text,
    active boolean
)
LANGUAGE sql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog
AS $$
    SELECT s.id, s.user_id, s.expires_at, s.revoked, u.username, u.role, u.active
    FROM public.sessions s
    JOIN public.users u ON u.id = s.user_id
    WHERE s.token_hash = p_token_hash
    LIMIT 1
$$;

CREATE OR REPLACE FUNCTION public.netcore_user_by_id(p_user_id text)
RETURNS TABLE (username text, role text, active boolean)
LANGUAGE sql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog
AS $$
    SELECT u.username, u.role, u.active
    FROM public.users u
    WHERE u.id = p_user_id
$$;

CREATE OR REPLACE FUNCTION public.netcore_login_lookup(p_username text)
RETURNS TABLE (id text, business_id text, password_hash text, role text, active boolean)
LANGUAGE sql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog
AS $$
    SELECT u.id, u.business_id, u.password_hash, u.role, u.active
    FROM public.users u
    WHERE u.username = p_username
$$;

CREATE OR REPLACE FUNCTION public.netcore_create_session(
    p_id text,
    p_business_id text,
    p_user_id text,
    p_token_hash text,
    p_expires_at bigint,
    p_ip text
)
RETURNS void
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog
AS $$
DECLARE
    expected_business_id text;
BEGIN
    SELECT u.business_id INTO expected_business_id
    FROM public.users u WHERE u.id = p_user_id;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'unknown user' USING ERRCODE = 'foreign_key_violation';
    END IF;
    IF p_business_id IS DISTINCT FROM expected_business_id THEN
        RAISE EXCEPTION 'session business does not match user'
            USING ERRCODE = 'check_violation';
    END IF;
    INSERT INTO public.sessions
        (id, business_id, user_id, token_hash, expires_at, revoked, created_at, ip)
    VALUES
        (p_id, p_business_id, p_user_id, p_token_hash, p_expires_at, false, now(), p_ip);
END
$$;

CREATE OR REPLACE FUNCTION public.netcore_touch_login(p_user_id text)
RETURNS void
LANGUAGE sql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog
AS $$
    UPDATE public.users SET last_login_at = now() WHERE id = p_user_id
$$;

CREATE OR REPLACE FUNCTION public.netcore_revoke_session(p_session_id text)
RETURNS void
LANGUAGE sql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog
AS $$
    UPDATE public.sessions SET revoked = true WHERE id = p_session_id
$$;

CREATE OR REPLACE FUNCTION public.netcore_password_hash(p_user_id text)
RETURNS text
LANGUAGE sql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog
AS $$
    SELECT u.password_hash FROM public.users u WHERE u.id = p_user_id
$$;

CREATE OR REPLACE FUNCTION public.netcore_change_password(
    p_user_id text,
    p_new_hash text,
    p_keep_session_id text
)
RETURNS void
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog
AS $$
BEGIN
    UPDATE public.users SET password_hash = p_new_hash WHERE id = p_user_id;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'unknown user' USING ERRCODE = 'foreign_key_violation';
    END IF;
    UPDATE public.sessions
    SET revoked = true
    WHERE user_id = p_user_id AND id <> p_keep_session_id;
END
$$;

REVOKE ALL ON FUNCTION
    public.netcore_authenticate(text),
    public.netcore_user_by_id(text),
    public.netcore_login_lookup(text),
    public.netcore_create_session(text, text, text, text, bigint, text),
    public.netcore_touch_login(text),
    public.netcore_revoke_session(text),
    public.netcore_password_hash(text),
    public.netcore_change_password(text, text, text)
FROM PUBLIC;

INSERT INTO schema_migrations(version) VALUES (2)
ON CONFLICT (version) DO NOTHING;

COMMIT;
