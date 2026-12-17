-- Messages too big for a NOTIFY payload (8000 bytes): the relay stores
-- each here, in the transaction that notifies its id, and every listening
-- process reads it by that id. A row is needed only for the moments the
-- listeners take to read it; the relay deletes rows older than its `keep`.
--
-- Unlogged: its rows are not written to the WAL nor copied to replicas,
-- and the table is emptied after a crash, which loses only messages in
-- flight.
CREATE UNLOGGED TABLE sokkel_live_relay (
    id bigserial PRIMARY KEY,
    body text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
