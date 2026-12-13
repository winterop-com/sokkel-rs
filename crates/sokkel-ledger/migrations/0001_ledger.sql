-- The books: one row per entry, and one per posting of an entry. Both are
-- written once and never changed; a correction is a new entry.

CREATE TABLE sokkel_ledger_entries (
    id              uuid PRIMARY KEY,
    -- What moved the money, as the program names it.
    kind            text NOT NULL,
    -- At most one entry per key: recording the same entry again with it
    -- adds nothing.
    idempotency_key text UNIQUE,
    -- The entry this one undoes, all or part of it.
    reverses        uuid REFERENCES sokkel_ledger_entries (id),
    -- The program's own notes: an object of strings.
    metadata        jsonb NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(metadata) = 'object'),
    -- When the money moved.
    at              timestamptz NOT NULL,
    -- When the entry was written.
    recorded_at     timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX sokkel_ledger_entries_at ON sokkel_ledger_entries (at);
CREATE INDEX sokkel_ledger_entries_reverses ON sokkel_ledger_entries (reverses)
    WHERE reverses IS NOT NULL;

-- An amount is what moved into the account; negative, out of it. The
-- postings of an entry sum to zero in each currency.
CREATE TABLE sokkel_ledger_postings (
    entry_id uuid NOT NULL REFERENCES sokkel_ledger_entries (id),
    -- Its place in the entry, from 1.
    line     integer NOT NULL CHECK (line >= 1),
    account  text NOT NULL,
    currency text NOT NULL CHECK (currency ~ '^[A-Z]{3}$'),
    amount   bigint NOT NULL CHECK (amount <> 0),
    -- The entry's time, kept here for balances and statements by time.
    at       timestamptz NOT NULL,
    PRIMARY KEY (entry_id, line)
);

CREATE INDEX sokkel_ledger_postings_account ON sokkel_ledger_postings (account, currency, at);

-- Every entry balances, checked when its transaction commits: its postings
-- sum to zero in each currency, and it has at least one. The trigger's
-- argument names the column that holds the entry's id.
CREATE FUNCTION sokkel_ledger_check_entry() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    entry uuid := (to_jsonb(NEW) ->> TG_ARGV[0])::uuid;
    off record;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM sokkel_ledger_postings WHERE entry_id = entry) THEN
        RAISE EXCEPTION 'ledger entry % has no postings', entry
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT currency, sum(amount) AS total INTO off
    FROM sokkel_ledger_postings WHERE entry_id = entry
    GROUP BY currency HAVING sum(amount) <> 0 LIMIT 1;
    IF FOUND THEN
        RAISE EXCEPTION 'ledger entry % does not balance: its % postings sum to %',
            entry, off.currency, off.total
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NULL;
END
$$;

CREATE CONSTRAINT TRIGGER sokkel_ledger_entries_balance
    AFTER INSERT ON sokkel_ledger_entries
    DEFERRABLE INITIALLY DEFERRED
    FOR EACH ROW EXECUTE FUNCTION sokkel_ledger_check_entry('id');

CREATE CONSTRAINT TRIGGER sokkel_ledger_postings_balance
    AFTER INSERT ON sokkel_ledger_postings
    DEFERRABLE INITIALLY DEFERRED
    FOR EACH ROW EXECUTE FUNCTION sokkel_ledger_check_entry('entry_id');

-- Postings are written with their entry: by the transaction that wrote it
-- (the rows share its `xmin`), never added to an entry already in the books,
-- and at the entry's time, so balances by time and the entry agree.
CREATE FUNCTION sokkel_ledger_postings_with_entry() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM sokkel_ledger_entries e WHERE e.id = NEW.entry_id AND e.at = NEW.at
    ) THEN
        RAISE EXCEPTION 'a posting of ledger entry % is not at the entry''s time', NEW.entry_id
            USING ERRCODE = 'check_violation';
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM sokkel_ledger_postings p
        JOIN sokkel_ledger_entries e ON e.id = p.entry_id
        WHERE p.entry_id = NEW.entry_id AND p.line = NEW.line AND p.xmin = e.xmin
    ) THEN
        RAISE EXCEPTION 'ledger entry % is already written: postings are added only with their entry',
            NEW.entry_id
            USING ERRCODE = 'restrict_violation';
    END IF;
    RETURN NULL;
END
$$;

CREATE TRIGGER sokkel_ledger_postings_with_entry
    AFTER INSERT ON sokkel_ledger_postings
    FOR EACH ROW EXECUTE FUNCTION sokkel_ledger_postings_with_entry();

-- Written once: no row is changed or deleted.
CREATE FUNCTION sokkel_ledger_append_only() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'the ledger is append-only: % on % is refused; record a reversal instead',
        TG_OP, TG_TABLE_NAME
        USING ERRCODE = 'restrict_violation';
END
$$;

CREATE TRIGGER sokkel_ledger_entries_append_only
    BEFORE UPDATE OR DELETE ON sokkel_ledger_entries
    FOR EACH ROW EXECUTE FUNCTION sokkel_ledger_append_only();

CREATE TRIGGER sokkel_ledger_postings_append_only
    BEFORE UPDATE OR DELETE ON sokkel_ledger_postings
    FOR EACH ROW EXECUTE FUNCTION sokkel_ledger_append_only();
