-- Platform authority is separate from community authority. A community admin
-- cannot create a platform role or impose a global sanction.
CREATE TABLE platform_roles (
    account_id uuid PRIMARY KEY REFERENCES members(account_id) ON DELETE CASCADE,
    role text NOT NULL CHECK (role IN ('platform_owner', 'platform_admin', 'trust_safety', 'support')),
    assigned_by uuid REFERENCES members(account_id) ON DELETE RESTRICT,
    assigned_at timestamptz NOT NULL DEFAULT now(),
    revoked_at timestamptz
);
CREATE INDEX platform_roles_active ON platform_roles(role) WHERE revoked_at IS NULL;

CREATE TABLE community_memberships (
    community_id text NOT NULL,
    account_id uuid NOT NULL REFERENCES members(account_id) ON DELETE CASCADE,
    role text NOT NULL DEFAULT 'member' CHECK (role IN ('owner', 'admin', 'moderator', 'member')),
    assigned_by uuid REFERENCES members(account_id) ON DELETE RESTRICT,
    assigned_at timestamptz NOT NULL DEFAULT now(),
    revoked_at timestamptz,
    PRIMARY KEY (community_id, account_id)
);
CREATE INDEX community_memberships_active ON community_memberships(community_id, role) WHERE revoked_at IS NULL;

CREATE TABLE platform_sanctions (
    id uuid PRIMARY KEY,
    account_id uuid NOT NULL REFERENCES members(account_id) ON DELETE RESTRICT,
    kind text NOT NULL CHECK (kind IN ('warning', 'suspension', 'permanent_ban')),
    starts_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz,
    reason text NOT NULL CHECK (length(reason) BETWEEN 1 AND 2000),
    actor_id uuid NOT NULL REFERENCES members(account_id) ON DELETE RESTRICT,
    case_id uuid,
    revoked_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    CHECK (kind = 'warning' OR expires_at IS NULL OR expires_at > starts_at)
);
CREATE INDEX platform_sanctions_active ON platform_sanctions(account_id, starts_at, expires_at) WHERE revoked_at IS NULL;

CREATE TABLE moderation_cases (
    id uuid PRIMARY KEY,
    scope text NOT NULL CHECK (scope IN ('platform', 'community')),
    community_id text,
    target_account uuid NOT NULL REFERENCES members(account_id) ON DELETE RESTRICT,
    status text NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'assigned', 'resolved', 'appealed', 'closed')),
    severity text NOT NULL DEFAULT 'normal' CHECK (severity IN ('low', 'normal', 'high', 'critical')),
    created_by uuid NOT NULL REFERENCES members(account_id) ON DELETE RESTRICT,
    assigned_to uuid REFERENCES members(account_id) ON DELETE RESTRICT,
    reason text NOT NULL CHECK (length(reason) BETWEEN 1 AND 2000),
    evidence jsonb NOT NULL DEFAULT '[]'::jsonb,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    CHECK ((scope = 'platform' AND community_id IS NULL) OR (scope = 'community' AND community_id IS NOT NULL))
);
CREATE INDEX moderation_cases_queue ON moderation_cases(scope, status, created_at DESC);

CREATE TABLE moderation_appeals (
    id uuid PRIMARY KEY,
    case_id uuid NOT NULL REFERENCES moderation_cases(id) ON DELETE RESTRICT,
    appellant uuid NOT NULL REFERENCES members(account_id) ON DELETE RESTRICT,
    statement text NOT NULL CHECK (length(statement) BETWEEN 1 AND 4000),
    status text NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'accepted', 'rejected')),
    decided_by uuid REFERENCES members(account_id) ON DELETE RESTRICT,
    decision text,
    created_at timestamptz NOT NULL DEFAULT now(),
    decided_at timestamptz
);

ALTER TABLE mod_log ADD COLUMN IF NOT EXISTS scope text NOT NULL DEFAULT 'community' CHECK (scope IN ('platform', 'community'));
ALTER TABLE mod_log ADD COLUMN IF NOT EXISTS case_id uuid;
ALTER TABLE mod_log ADD COLUMN IF NOT EXISTS permission_scope text NOT NULL DEFAULT 'community.moderation';

CREATE OR REPLACE FUNCTION prevent_moderation_log_mutation() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'moderation audit records are append-only';
END;
$$;
DROP TRIGGER IF EXISTS mod_log_append_only ON mod_log;
CREATE TRIGGER mod_log_append_only BEFORE UPDATE OR DELETE ON mod_log FOR EACH ROW EXECUTE FUNCTION prevent_moderation_log_mutation();
