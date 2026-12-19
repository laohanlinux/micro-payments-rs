BEGIN;

ALTER TABLE notifications DROP COLUMN locked_at;
ALTER TABLE notifications DROP COLUMN status;

COMMIT;
