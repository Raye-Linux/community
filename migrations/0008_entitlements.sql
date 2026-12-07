-- Account entitlements: plan history, badges and Raye Sparks.
-- No billing here: subscription rows come from administrators (development and
-- testing grants) or, later, a separate payment service. Everyone else is Free.

CREATE TABLE subscriptions (
    id          bigserial PRIMARY KEY,
    account_id  uuid NOT NULL REFERENCES members ON DELETE CASCADE,
    tier        text NOT NULL CHECK (tier IN ('plus')),
    -- 'active' renews, 'canceled' stays valid until expires_at, 'revoked' ends now.
    status      text NOT NULL CHECK (status IN ('active', 'canceled', 'revoked')),
    source      text NOT NULL CHECK (source IN ('dev', 'grant', 'provider')),
    started_at  timestamptz NOT NULL DEFAULT now(),
    expires_at  timestamptz NOT NULL,
    granted_by  uuid REFERENCES members ON DELETE SET NULL,
    created_at  timestamptz NOT NULL DEFAULT now(),
    CHECK (expires_at > started_at)
);
CREATE INDEX subscriptions_account ON subscriptions (account_id, expires_at DESC);

CREATE TABLE badges (
    id           text PRIMARY KEY,
    name         text NOT NULL,
    description  text NOT NULL,
    -- Kept after the reason it was earned ends (Early Supporter after cancelling).
    permanent    boolean NOT NULL DEFAULT true,
    -- Derived from other state (Raye Plus, Spark Supporter): never stored per account.
    derived      boolean NOT NULL DEFAULT false,
    -- Only a server administrator may award it, and never to themselves.
    privileged   boolean NOT NULL DEFAULT true,
    max_level    integer NOT NULL DEFAULT 0,
    sort         integer NOT NULL DEFAULT 0
);

INSERT INTO badges (id, name, description, permanent, derived, privileged, max_level, sort) VALUES
    ('founder',          'Founder',           'Founded Raye.',                                         true,  false, true, 0, 0),
    ('raye-staff',       'Raye Staff',        'Works on Raye.',                                        false, false, true, 0, 1),
    ('moderator',        'Moderator',         'Keeps the community safe.',                             false, false, true, 0, 2),
    ('developer',        'Developer',         'Builds software for Raye.',                             true,  false, true, 0, 3),
    ('contributor',      'Contributor',       'Contributed code, translations or documentation.',      true,  false, true, 0, 4),
    ('bug-hunter',       'Bug Hunter',        'Reported bugs that got fixed.',                         true,  false, true, 3, 5),
    ('verified',         'Verified',          'Identity confirmed by Raye.',                           false, false, true, 0, 6),
    ('community-partner','Community Partner', 'Runs a partnered community.',                           false, false, true, 0, 7),
    ('raye-plus',        'Raye Plus',         'Supports Raye with a Raye Plus membership.',            false, true,  true, 6, 8),
    ('spark-supporter',  'Spark Supporter',   'Gives Sparks to a community.',                          false, true,  true, 0, 9),
    ('early-supporter',  'Early Supporter',   'Joined Raye Plus during the launch period.',            true,  false, true, 0, 10),
    ('early-member',     'Early Member',      'Joined Raye Community during early access.',            true,  false, true, 0, 11);

CREATE TABLE account_badges (
    account_id  uuid NOT NULL REFERENCES members ON DELETE CASCADE,
    badge_id    text NOT NULL REFERENCES badges ON DELETE CASCADE,
    level       integer NOT NULL DEFAULT 0,
    awarded_at  timestamptz NOT NULL DEFAULT now(),
    expires_at  timestamptz,
    awarded_by  uuid REFERENCES members ON DELETE SET NULL,
    revoked_at  timestamptz,
    hidden      boolean NOT NULL DEFAULT false,
    PRIMARY KEY (account_id, badge_id)
);

-- Communities that can receive Sparks (provisioned by Raye administrators).
CREATE TABLE communities (
    id              text PRIMARY KEY,
    name            text NOT NULL,
    sparks_eligible boolean NOT NULL DEFAULT true,
    created_at      timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE spark_allocations (
    id            bigserial PRIMARY KEY,
    account_id    uuid NOT NULL REFERENCES members ON DELETE CASCADE,
    community_id  text NOT NULL REFERENCES communities ON DELETE CASCADE,
    assigned_at   timestamptz NOT NULL DEFAULT now(),
    released_at   timestamptz,
    CHECK (released_at IS NULL OR released_at >= assigned_at)
);
CREATE INDEX spark_allocations_active ON spark_allocations (community_id) WHERE released_at IS NULL;
CREATE INDEX spark_allocations_account ON spark_allocations (account_id, assigned_at DESC);
