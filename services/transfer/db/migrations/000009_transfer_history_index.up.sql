BEGIN;

-- The admin API lists transfer history newest first, optionally per user.
CREATE INDEX transfers_history_idx ON transfers (created_at DESC, id DESC);
CREATE INDEX transfers_user_history_idx
    ON transfers (user_id, created_at DESC, id DESC);

COMMIT;
