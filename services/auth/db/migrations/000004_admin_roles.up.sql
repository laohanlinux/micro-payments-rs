BEGIN;

-- Operations and risk staff may manage users and review transfers. A CHECK
-- keeps unknown role names out while staying easy to extend in a migration.
ALTER TABLE users DROP CONSTRAINT users_roles_check;
ALTER TABLE users ADD CONSTRAINT users_roles_check
    CHECK (roles <@ ARRAY['admin', 'reviewer']);

-- auth_app may change a user's roles, and nothing else about the row.
GRANT UPDATE (roles) ON users TO auth_app;

-- Sensitive actions: who changed whose roles, to what, and from where. Rows
-- are only ever added: auth_app may INSERT, and nothing else.
CREATE TABLE audit_log (
    id         bigint      GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    at         timestamptz NOT NULL DEFAULT now(),
    actor      text        NOT NULL,
    action     text        NOT NULL,
    target     text        NOT NULL,
    details    jsonb       NOT NULL DEFAULT '{}',
    client     text        NOT NULL DEFAULT '',
    request_id text        NOT NULL DEFAULT '',
    trace_id   text        NOT NULL DEFAULT ''
);
REVOKE ALL ON audit_log FROM auth_app;
GRANT INSERT ON audit_log TO auth_app;

COMMIT;
