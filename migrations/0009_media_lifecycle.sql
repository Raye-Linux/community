-- Raye Flow storage accounting and attachment lifecycle.
-- A media object is one stored upload (an mxc URI, ciphertext for encrypted rooms).
-- Its quota cost belongs to the uploader while it is reserved or live; references
-- are the messages that point at it. Unreferenced objects are collected after a
-- retention delay; deletion is a state change first, the file purge comes after.

CREATE TABLE media_objects (
    id           bigserial PRIMARY KEY,
    owner        uuid NOT NULL REFERENCES members ON DELETE CASCADE,
    -- Set at commit; NULL while the upload is only reserved.
    mxc          text UNIQUE,
    bytes        bigint NOT NULL CHECK (bytes >= 0),
    -- reserved -> live -> deleted (purge pending) -> purged
    state        text NOT NULL CHECK (state IN ('reserved', 'live', 'deleted', 'purged')),
    created_at   timestamptz NOT NULL DEFAULT now(),
    -- Reservation deadline, then (once live) the end of the unreferenced grace period.
    expires_at   timestamptz NOT NULL,
    deleted_at   timestamptz,
    CHECK (state IN ('reserved', 'purged') OR mxc IS NOT NULL)
);
CREATE INDEX media_objects_owner ON media_objects (owner) WHERE state IN ('reserved', 'live');
CREATE INDEX media_objects_due ON media_objects (expires_at) WHERE state IN ('reserved', 'live');

CREATE TABLE media_refs (
    media_id   bigint NOT NULL REFERENCES media_objects ON DELETE CASCADE,
    room_id    text NOT NULL,
    event_id   text NOT NULL,
    added_by   uuid NOT NULL REFERENCES members ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (media_id, event_id)
);
CREATE INDEX media_refs_event ON media_refs (event_id);
