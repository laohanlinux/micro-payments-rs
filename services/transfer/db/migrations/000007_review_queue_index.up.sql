BEGIN;

-- The review queue lists in_review transfers oldest-waiting first.
CREATE INDEX transfers_in_review_queue_idx
    ON transfers (updated_at, id)
    WHERE state = 'in_review';

COMMIT;
