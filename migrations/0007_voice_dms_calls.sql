-- Permanent voice channels, extended channel permissions, group DMs, and call history.

CREATE TABLE IF NOT EXISTS channel_metadata (
    room_id           TEXT PRIMARY KEY,
    channel_type      TEXT NOT NULL DEFAULT 'text' CHECK (channel_type IN ('text', 'voice', 'category')),
    name              TEXT NOT NULL DEFAULT '',
    is_private        BOOLEAN NOT NULL DEFAULT false,
    category_id       TEXT,
    position          INTEGER NOT NULL DEFAULT 0,
    user_limit        INTEGER NOT NULL DEFAULT 0 CHECK (user_limit >= 0 AND user_limit <= 99),
    max_bitrate_kbps  INTEGER NOT NULL DEFAULT 96 CHECK (max_bitrate_kbps >= 16 AND max_bitrate_kbps <= 512),
    max_video_quality TEXT NOT NULL DEFAULT '1080p60',
    allow_video       BOOLEAN NOT NULL DEFAULT true,
    allow_screen      BOOLEAN NOT NULL DEFAULT true,
    updated_at        TIMESTAMPTZ NOT NULL DEFAULT now()
);

ALTER TABLE channel_overrides
    ADD COLUMN IF NOT EXISTS allow_connect BOOLEAN,
    ADD COLUMN IF NOT EXISTS allow_speak   BOOLEAN,
    ADD COLUMN IF NOT EXISTS allow_video   BOOLEAN,
    ADD COLUMN IF NOT EXISTS allow_screen  BOOLEAN;

CREATE TABLE IF NOT EXISTS group_dm_rooms (
    room_id    TEXT PRIMARY KEY,
    name       TEXT NOT NULL,
    creator_id UUID NOT NULL REFERENCES members(account_id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS group_dm_members (
    room_id    TEXT NOT NULL REFERENCES group_dm_rooms(room_id) ON DELETE CASCADE,
    account_id UUID NOT NULL REFERENCES members(account_id) ON DELETE CASCADE,
    mxid       TEXT NOT NULL,
    joined_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (room_id, account_id)
);

CREATE INDEX IF NOT EXISTS idx_group_dm_members_account ON group_dm_members(account_id);

CREATE TABLE IF NOT EXISTS call_history (
    id         UUID PRIMARY KEY,
    room_id    TEXT NOT NULL,
    caller_id  UUID NOT NULL REFERENCES members(account_id) ON DELETE CASCADE,
    is_group   BOOLEAN NOT NULL DEFAULT false,
    video      BOOLEAN NOT NULL DEFAULT false,
    status     TEXT NOT NULL CHECK (status IN ('ringing', 'accepted', 'declined', 'missed', 'cancelled', 'ended')),
    started_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    ended_at   TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS idx_call_history_room ON call_history(room_id, started_at DESC);

CREATE TABLE IF NOT EXISTS missed_calls (
    id          BIGSERIAL PRIMARY KEY,
    call_id     UUID NOT NULL REFERENCES call_history(id) ON DELETE CASCADE,
    account_id  UUID NOT NULL REFERENCES members(account_id) ON DELETE CASCADE,
    room_id     TEXT NOT NULL,
    caller_id   UUID NOT NULL REFERENCES members(account_id) ON DELETE CASCADE,
    caller_name TEXT NOT NULL,
    video       BOOLEAN NOT NULL DEFAULT false,
    seen        BOOLEAN NOT NULL DEFAULT false,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_missed_calls_account ON missed_calls(account_id, seen, created_at DESC);

-- Enrich default system roles with voice and moderation permissions without clobbering custom edits.
UPDATE server_roles
SET permissions = jsonb_build_object(
    'connect_voice', id <> 'muted',
    'speak_voice', id <> 'muted',
    'stream_video', id <> 'muted',
    'share_screen', id <> 'muted',
    'mute_members', power_level >= 50,
    'deafen_members', power_level >= 50,
    'move_members', power_level >= 50,
    'disconnect_members', power_level >= 50
) || permissions;
