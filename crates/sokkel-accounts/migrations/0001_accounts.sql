-- sokkel-accounts: accounts, their sessions, and the first-run claim.
-- Recorded in its own history table, _sokkel_accounts_migrations.

create table sokkel_accounts (
    id uuid primary key,
    -- The address as typed, shown back to its owner.
    email text not null,
    -- The address normalized (trimmed, lower case): one account each.
    email_key text not null,
    -- argon2id, as a PHC string with its own parameters.
    password_hash text not null,
    -- The application's role names, in its order.
    roles text[] not null default '{}',
    created_at timestamptz not null default now(),
    constraint sokkel_accounts_email_key unique (email_key)
);

create table sokkel_account_sessions (
    -- SHA-256 of the session's token; the token itself is never stored.
    token_hash bytea primary key check (length(token_hash) = 32),
    account_id uuid not null references sokkel_accounts (id) on delete cascade,
    -- What the device called itself, such as "Firefox on a Mac".
    label text not null default '',
    created_at timestamptz not null,
    -- The last use recorded; the session lapses after the idle time.
    last_used_at timestamptz not null
);

create index sokkel_account_sessions_account on sokkel_account_sessions (account_id);
create index sokkel_account_sessions_last_used on sokkel_account_sessions (last_used_at);

-- One row once the installation is claimed by its first administrator.
create table sokkel_accounts_claim (
    only_row boolean primary key default true check (only_row),
    account_id uuid not null references sokkel_accounts (id),
    claimed_at timestamptz not null default now()
);
