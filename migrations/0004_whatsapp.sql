-- WhatsApp: the queue of outgoing messages, incoming messages and requests to
-- register. Times are RFC 3339 UTC text. The settings are `wa_*` rows of
-- `app_settings`.

CREATE TABLE wa_outbox (
    id              INTEGER PRIMARY KEY,
    kind            TEXT NOT NULL
                    CHECK (kind IN ('balasan','konfirmasi','ditolak','tagihan','hafalan')),
    priority        INTEGER NOT NULL CHECK (priority BETWEEN 1 AND 4), -- lowest first
    guardian_id     INTEGER REFERENCES guardians(id) ON DELETE SET NULL,
    -- What it is about: the santri for every kind but balasan (none for a photo
    -- whose santri is not known), the payment for konfirmasi, the proof for
    -- ditolak.
    santri_id       INTEGER REFERENCES santri(id) ON DELETE SET NULL,
    payment_id      INTEGER REFERENCES payments(id) ON DELETE SET NULL,
    proof_id        INTEGER REFERENCES transfer_proofs(id) ON DELETE SET NULL,
    to_number       TEXT NOT NULL,
    body            TEXT NOT NULL,
    params          TEXT, -- JSON array of strings, for templates
    bill_ids        TEXT, -- JSON array: the bills a tagihan message asks to pay
    status          TEXT NOT NULL DEFAULT 'menunggu'
                    CHECK (status IN ('menunggu','terkirim','gagal','manual')),
    attempts        INTEGER NOT NULL DEFAULT 0,
    next_attempt_at TEXT NOT NULL,
    queued_at       TEXT NOT NULL, -- reset on retry
    first_attempt_at TEXT, -- the first send that may work later; cleared on retry
    last_error      TEXT,
    wa_message_id   TEXT,
    dedupe_key      TEXT UNIQUE,
    created_at      TEXT NOT NULL,
    sent_at         TEXT,
    marked_by       INTEGER REFERENCES users(id),
    -- A reply to a number that was not connected, which is capped per day.
    to_stranger     INTEGER NOT NULL DEFAULT 0 CHECK (to_stranger IN (0,1))
);

CREATE INDEX wa_outbox_queue ON wa_outbox(status, priority, id);
-- Who was sent something lately, for the daily limit.
CREATE INDEX wa_outbox_recipient ON wa_outbox(to_number, sent_at);
-- Delivery reports from Meta name the message by its id.
CREATE INDEX wa_outbox_message ON wa_outbox(wa_message_id);

CREATE TABLE wa_inbox (
    id            INTEGER PRIMARY KEY,
    wa_message_id TEXT NOT NULL UNIQUE,
    from_number   TEXT NOT NULL,
    guardian_id   INTEGER REFERENCES guardians(id) ON DELETE SET NULL,
    kind          TEXT NOT NULL CHECK (kind IN ('teks','gambar','lain')),
    body          TEXT,
    media_id      TEXT,
    proof_id      INTEGER REFERENCES transfer_proofs(id),
    needs_admin   INTEGER NOT NULL DEFAULT 0 CHECK (needs_admin IN (0,1)),
    handled_at    TEXT,
    received_at   TEXT NOT NULL
);

CREATE INDEX wa_inbox_from ON wa_inbox(from_number, received_at);
CREATE INDEX wa_inbox_open ON wa_inbox(needs_admin, handled_at);

CREATE TABLE wa_registrations (
    id          INTEGER PRIMARY KEY,
    from_number TEXT NOT NULL,
    nis         TEXT NOT NULL,
    santri_id   INTEGER REFERENCES santri(id) ON DELETE SET NULL,
    status      TEXT NOT NULL DEFAULT 'menunggu'
                CHECK (status IN ('menunggu','disetujui','ditolak')),
    created_at  TEXT NOT NULL,
    decided_by  INTEGER REFERENCES users(id),
    decided_at  TEXT
);

-- One open request per number and santri.
CREATE UNIQUE INDEX wa_registrations_open
    ON wa_registrations(from_number, nis) WHERE status = 'menunggu';
