-- Independent CarbonForge communities. These rows never participate in the
-- primary-community server_roles/channel_metadata permission tables.
CREATE TABLE community_requests (
    id               uuid PRIMARY KEY,
    created_by       uuid NOT NULL REFERENCES members(account_id) ON DELETE CASCADE,
    idempotency_key  text NOT NULL CHECK (length(idempotency_key) BETWEEN 8 AND 80),
    payload          jsonb NOT NULL,
    state            text NOT NULL DEFAULT 'creating' CHECK (state IN ('creating', 'complete', 'failed')),
    community_id     text,
    last_error       text,
    created_at       timestamptz NOT NULL DEFAULT now(),
    updated_at       timestamptz NOT NULL DEFAULT now(),
    UNIQUE (created_by, idempotency_key)
);
CREATE INDEX community_requests_pending ON community_requests(created_by, state);

CREATE TABLE community_provisioning_rooms (
    request_id       uuid NOT NULL REFERENCES community_requests(id) ON DELETE CASCADE,
    kind             text NOT NULL CHECK (kind IN ('root', 'category', 'text', 'voice')),
    alias            text NOT NULL,
    room_id          text NOT NULL UNIQUE,
    name             text NOT NULL,
    created_at       timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (request_id, kind, alias)
);

CREATE TABLE community_channels (
    room_id           text PRIMARY KEY,
    community_id      text NOT NULL REFERENCES communities(id) ON DELETE CASCADE,
    category_id       text,
    channel_type      text NOT NULL CHECK (channel_type IN ('text', 'voice', 'category')),
    name              text NOT NULL,
    topic             text NOT NULL DEFAULT '',
    is_private        boolean NOT NULL DEFAULT false,
    position          integer NOT NULL DEFAULT 0,
    user_limit        integer NOT NULL DEFAULT 0 CHECK (user_limit BETWEEN 0 AND 99),
    max_bitrate_kbps  integer NOT NULL DEFAULT 96 CHECK (max_bitrate_kbps BETWEEN 16 AND 512),
    max_video_quality text NOT NULL DEFAULT '1080p60',
    allow_video       boolean NOT NULL DEFAULT true,
    allow_screen      boolean NOT NULL DEFAULT true,
    created_at        timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX community_channels_order ON community_channels(community_id, category_id, position);

CREATE TABLE community_role_permissions (
    community_id      text NOT NULL REFERENCES communities(id) ON DELETE CASCADE,
    role              text NOT NULL CHECK (role IN ('owner', 'admin', 'moderator', 'member')),
    permissions       jsonb NOT NULL DEFAULT '{}'::jsonb,
    PRIMARY KEY (community_id, role)
);

CREATE TABLE community_invitations (
    id                uuid PRIMARY KEY,
    community_id      text NOT NULL REFERENCES communities(id) ON DELETE CASCADE,
    token_hash        bytea UNIQUE NOT NULL,
    created_by        uuid NOT NULL REFERENCES members(account_id) ON DELETE CASCADE,
    expires_at        timestamptz NOT NULL,
    max_uses          integer NOT NULL CHECK (max_uses BETWEEN 1 AND 1000),
    used_count        integer NOT NULL DEFAULT 0 CHECK (used_count >= 0),
    created_at        timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX community_invitations_lookup ON community_invitations(token_hash, expires_at);

ALTER TABLE communities ADD COLUMN description text NOT NULL DEFAULT '';
ALTER TABLE communities ADD COLUMN icon_mxc text;
ALTER TABLE communities ADD COLUMN banner_mxc text;
ALTER TABLE communities ADD COLUMN owner_account uuid REFERENCES members(account_id) ON DELETE SET NULL;
ALTER TABLE communities ADD COLUMN created_by uuid REFERENCES members(account_id) ON DELETE SET NULL;
