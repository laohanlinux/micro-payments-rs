BEGIN;

-- The admin API reads recorded review actions back to operators. Rows stay
-- append-only: transfer_app may select them, never update or delete them.
GRANT SELECT ON audit_log TO transfer_app;

-- The admin API lists the newest entries first.
CREATE INDEX audit_log_order_idx ON audit_log (at DESC, id DESC);

COMMIT;
