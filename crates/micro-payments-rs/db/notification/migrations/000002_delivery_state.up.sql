BEGIN;

-- A notification is claimed before the email is sent, so the SMTP call never
-- holds a database transaction open. The lease lets a retry take over a row
-- whose worker died before it could mark the row sent.
ALTER TABLE notifications ADD COLUMN status text NOT NULL DEFAULT 'sent'
    CHECK (status IN ('sending', 'sent'));
ALTER TABLE notifications ADD COLUMN locked_at timestamptz;

COMMIT;
