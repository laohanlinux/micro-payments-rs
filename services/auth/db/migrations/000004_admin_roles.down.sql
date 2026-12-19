DROP TABLE audit_log;
REVOKE UPDATE (roles) ON users FROM auth_app;
ALTER TABLE users DROP CONSTRAINT users_roles_check;
UPDATE users SET roles = array_remove(roles, 'admin');
ALTER TABLE users ADD CONSTRAINT users_roles_check
    CHECK (roles <@ ARRAY['reviewer']);
