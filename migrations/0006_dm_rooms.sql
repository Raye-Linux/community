-- 1-on-1 Direct Message rooms between Raye Community members.
CREATE TABLE IF NOT EXISTS dm_rooms (
    user_a     TEXT NOT NULL,
    user_b     TEXT NOT NULL,
    room_id    TEXT NOT NULL UNIQUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (user_a, user_b),
    CHECK (user_a < user_b)
);
