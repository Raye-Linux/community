-- Raye Community, first schema. The person is the Raye account: this server
-- keeps only what the chat needs (the id, the display name the account gave
-- at the last sign-in, a role), never an email or a password.

CREATE TABLE members (
    account_id    uuid PRIMARY KEY,
    name          text NOT NULL,
    role          text NOT NULL DEFAULT 'member' CHECK (role IN ('member', 'moderator', 'staff')),
    created_at    timestamptz NOT NULL DEFAULT now(),
    last_seen_at  timestamptz NOT NULL DEFAULT now(),
    muted_until   timestamptz,
    mute_reason   text,
    -- 'infinity' for a permanent ban.
    banned_until  timestamptz,
    ban_reason    text
);
CREATE INDEX members_name ON members (lower(name) text_pattern_ops);

CREATE TABLE sessions (
    token_hash  bytea PRIMARY KEY,
    account_id  uuid NOT NULL REFERENCES members ON DELETE CASCADE,
    csrf        text NOT NULL,
    created_at  timestamptz NOT NULL DEFAULT now(),
    expires_at  timestamptz NOT NULL
);
CREATE INDEX sessions_account ON sessions (account_id);

-- A ticket from the account server works once.
CREATE TABLE used_tickets (
    nonce       text PRIMARY KEY,
    expires_at  timestamptz NOT NULL
);

CREATE TABLE channels (
    id          bigserial PRIMARY KEY,
    slug        text NOT NULL UNIQUE,
    name        text NOT NULL,
    topic       text NOT NULL DEFAULT '',
    position    int NOT NULL DEFAULT 0,
    -- Only moderators and staff post; everyone reads.
    read_only   boolean NOT NULL DEFAULT false,
    created_at  timestamptz NOT NULL DEFAULT now()
);

INSERT INTO channels (slug, name, topic, position, read_only) VALUES
    ('announcements', 'announcements', 'News from the Raye Team.', 0, true),
    ('general', 'general', 'Talk about anything, in any language.', 1, false),
    ('help', 'help', 'Ask for help with Raye Linux.', 2, false),
    ('gaming', 'gaming', 'Games and Windows apps on Raye.', 3, false);

CREATE TABLE messages (
    id          bigserial PRIMARY KEY,
    channel_id  bigint NOT NULL REFERENCES channels ON DELETE CASCADE,
    author_id   uuid NOT NULL REFERENCES members ON DELETE CASCADE,
    body        text NOT NULL,
    created_at  timestamptz NOT NULL DEFAULT now(),
    deleted_at  timestamptz,
    deleted_by  uuid
);
CREATE INDEX messages_channel ON messages (channel_id, id DESC) WHERE deleted_at IS NULL;

CREATE TABLE reports (
    id           bigserial PRIMARY KEY,
    message_id   bigint NOT NULL REFERENCES messages ON DELETE CASCADE,
    reporter_id  uuid NOT NULL REFERENCES members ON DELETE CASCADE,
    reason       text NOT NULL,
    status       text NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'resolved', 'dismissed')),
    created_at   timestamptz NOT NULL DEFAULT now(),
    handled_by   uuid,
    handled_at   timestamptz,
    UNIQUE (message_id, reporter_id)
);
CREATE INDEX reports_open ON reports (id) WHERE status = 'open';

-- Every action of a moderator or staff member, kept.
CREATE TABLE mod_log (
    id              bigserial PRIMARY KEY,
    actor_id        uuid NOT NULL,
    action          text NOT NULL,
    target_account  uuid,
    target_message  bigint,
    reason          text NOT NULL DEFAULT '',
    details         jsonb NOT NULL DEFAULT '{}',
    created_at      timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE friend_requests (
    from_id     uuid NOT NULL REFERENCES members ON DELETE CASCADE,
    to_id       uuid NOT NULL REFERENCES members ON DELETE CASCADE,
    created_at  timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (from_id, to_id),
    CHECK (from_id <> to_id)
);
CREATE INDEX friend_requests_to ON friend_requests (to_id);

-- One row per pair, the smaller id first.
CREATE TABLE friends (
    a      uuid NOT NULL REFERENCES members ON DELETE CASCADE,
    b      uuid NOT NULL REFERENCES members ON DELETE CASCADE,
    since  timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (a, b),
    CHECK (a < b)
);
CREATE INDEX friends_b ON friends (b);
