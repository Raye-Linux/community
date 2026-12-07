-- Sync Raye Account profile picture etag and short-lived fetch token for Matrix.
ALTER TABLE members ADD COLUMN IF NOT EXISTS avatar_etag TEXT;
ALTER TABLE sessions ADD COLUMN IF NOT EXISTS avatar_token TEXT;
ALTER TABLE sessions ADD COLUMN IF NOT EXISTS avatar_token_expires_at TIMESTAMPTZ;
