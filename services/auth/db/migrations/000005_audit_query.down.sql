BEGIN;

DROP INDEX audit_log_order_idx;
REVOKE SELECT ON audit_log FROM auth_app;

COMMIT;
