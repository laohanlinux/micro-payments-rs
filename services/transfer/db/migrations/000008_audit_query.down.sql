BEGIN;

DROP INDEX audit_log_order_idx;
REVOKE SELECT ON audit_log FROM transfer_app;

COMMIT;
