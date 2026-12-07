-- Discord-style server roles, member role assignments, and per-channel permission overrides.

CREATE TABLE IF NOT EXISTS server_roles (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL,
    color       TEXT NOT NULL DEFAULT '#99aab5',
    power_level INTEGER NOT NULL UNIQUE,
    permissions JSONB NOT NULL DEFAULT '{}'::jsonb,
    is_system   BOOLEAN NOT NULL DEFAULT false,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS member_roles (
    account_id  UUID NOT NULL REFERENCES members(account_id) ON DELETE CASCADE,
    role_id     TEXT NOT NULL REFERENCES server_roles(id) ON DELETE CASCADE,
    assigned_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (account_id, role_id)
);

CREATE TABLE IF NOT EXISTS channel_overrides (
    room_id    TEXT NOT NULL,
    role_id    TEXT NOT NULL REFERENCES server_roles(id) ON DELETE CASCADE,
    allow_view BOOLEAN,
    allow_send BOOLEAN,
    PRIMARY KEY (room_id, role_id)
);

INSERT INTO server_roles (id, name, color, power_level, permissions, is_system) VALUES
    ('raye-team',   'Raye Team',   '#7b3cff', 90, '{"administrator":true,"manage_channels":true,"manage_roles":true,"kick_ban":true,"manage_messages":true,"mention_everyone":true,"send_messages":true}'::jsonb, true),
    ('admin',       'Admin',       '#ef4444', 70, '{"administrator":true,"manage_channels":true,"manage_roles":true,"kick_ban":true,"manage_messages":true,"mention_everyone":true,"send_messages":true}'::jsonb, true),
    ('bot',         'Bot',         '#8d55ff', 60, '{"manage_messages":true,"mention_everyone":true,"send_messages":true}'::jsonb, true),
    ('moderator',   'Moderator',   '#2ecc71', 50, '{"kick_ban":true,"manage_messages":true,"mention_everyone":true,"send_messages":true}'::jsonb, true),
    ('developer',   'Developer',   '#38bdf8', 40, '{"send_messages":true}'::jsonb, false),
    ('translator',  'Translator',  '#f59e0b', 35, '{"send_messages":true}'::jsonb, false),
    ('designer',    'Designer',    '#ec4899', 30, '{"send_messages":true}'::jsonb, false),
    ('contributor', 'Contributor', '#06b6d4', 25, '{"send_messages":true}'::jsonb, false),
    ('beta-tester', 'Beta Tester', '#a855f7', 15, '{"send_messages":true}'::jsonb, false),
    ('og-tester',   'OG Tester',   '#eab308', 10, '{"send_messages":true}'::jsonb, false),
    ('members',     'Members',     '#c8c5d6',  0, '{"send_messages":true}'::jsonb, true),
    ('muted',       'Muted',       '#888888', -1, '{"send_messages":false}'::jsonb, true)
ON CONFLICT (id) DO NOTHING;
