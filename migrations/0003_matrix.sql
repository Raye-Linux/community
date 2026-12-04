-- The Matrix name of each account, fixed at its first Matrix sign-in.
CREATE TABLE matrix_users (
    account_id UUID PRIMARY KEY,
    localpart TEXT NOT NULL UNIQUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
