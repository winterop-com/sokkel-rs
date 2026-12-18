-- What each relay's hub watches, so the other relays send it only the
-- messages of those topics. A relay adds a row when its hub has a topic's
-- first subscriber and removes it when the last goes, in the transaction
-- that notifies the change; a relay starting reads them all.
CREATE UNLOGGED TABLE sokkel_live_interest (
    channel text NOT NULL,
    relay text NOT NULL,
    topic text NOT NULL,
    PRIMARY KEY (channel, relay, topic)
);

-- The relays on each channel, and when each was last heard from: one not
-- heard from for a while has stopped without saying so, and its interest
-- is deleted.
CREATE UNLOGGED TABLE sokkel_live_relays (
    channel text NOT NULL,
    relay text NOT NULL,
    seen_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (channel, relay)
);
