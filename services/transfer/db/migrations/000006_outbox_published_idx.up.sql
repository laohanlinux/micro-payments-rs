BEGIN;

-- Cleanup deletes published rows by age; the unpublished index doesn't serve it.
CREATE INDEX outbox_published_at_idx ON outbox (published_at)
    WHERE published_at IS NOT NULL;

COMMIT;
