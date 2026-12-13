-- Notes, the example resource: each written by one account. The accounts'
-- tables (sokkel_accounts) are made first by sokkel-accounts' own
-- migrations. Replace notes with your own first table in a new migration;
-- never edit a migration that has been applied.

create table notes (
    id uuid primary key,
    account_id uuid not null references sokkel_accounts (id) on delete cascade,
    title text not null check (char_length(title) between 1 and 120),
    text text not null default '' check (char_length(text) <= 2000),
    written_at timestamptz not null
);

create index notes_latest on notes (account_id, written_at desc, id desc);
