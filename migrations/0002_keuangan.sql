-- Finance. Money is whole rupiah (INTEGER). Times are RFC 3339 UTC text, dates are
-- local YYYY-MM-DD, billing periods are YYYY-MM.

CREATE TABLE app_settings (
    key   TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
);

CREATE TABLE bank_accounts (
    id             INTEGER PRIMARY KEY,
    bank_name      TEXT NOT NULL,
    account_number TEXT NOT NULL,
    account_holder TEXT NOT NULL,
    active         INTEGER NOT NULL DEFAULT 1,
    created_at     TEXT NOT NULL
);

CREATE TABLE fee_types (
    id             INTEGER PRIMARY KEY,
    name           TEXT UNIQUE NOT NULL COLLATE NOCASE,
    default_amount INTEGER NOT NULL CHECK (default_amount > 0),
    recurrence     TEXT NOT NULL CHECK (recurrence IN ('bulanan','sekali')),
    gender         TEXT CHECK (gender IN ('L','P')), -- NULL: everyone
    active         INTEGER NOT NULL DEFAULT 1,
    created_at     TEXT NOT NULL
);

-- No rows for a fee type means it applies to all classes.
CREATE TABLE fee_type_classes (
    fee_type_id INTEGER NOT NULL REFERENCES fee_types(id) ON DELETE CASCADE,
    class_id    INTEGER NOT NULL REFERENCES classes(id) ON DELETE CASCADE,
    PRIMARY KEY (fee_type_id, class_id)
);

CREATE TABLE discounts (
    id          INTEGER PRIMARY KEY,
    santri_id   INTEGER NOT NULL REFERENCES santri(id) ON DELETE CASCADE,
    fee_type_id INTEGER NOT NULL REFERENCES fee_types(id) ON DELETE CASCADE,
    kind        TEXT NOT NULL CHECK (kind IN ('nominal','persen')),
    value       INTEGER NOT NULL CHECK (value > 0), -- persen: 1-100
    reason      TEXT NOT NULL,
    created_at  TEXT NOT NULL,
    UNIQUE (santri_id, fee_type_id)
);

CREATE TABLE bills (
    id              INTEGER PRIMARY KEY,
    santri_id       INTEGER NOT NULL REFERENCES santri(id) ON DELETE RESTRICT,
    fee_type_id     INTEGER NOT NULL REFERENCES fee_types(id) ON DELETE RESTRICT,
    period          TEXT NOT NULL,
    title           TEXT NOT NULL,
    gross_amount    INTEGER NOT NULL CHECK (gross_amount > 0),
    discount_amount INTEGER NOT NULL DEFAULT 0 CHECK (discount_amount >= 0),
    discount_reason TEXT,
    amount          INTEGER NOT NULL CHECK (amount > 0),
    paid_amount     INTEGER NOT NULL DEFAULT 0
                    CHECK (paid_amount >= 0 AND paid_amount <= amount),
    status          TEXT NOT NULL CHECK (status IN ('belum','sebagian','lunas','batal')),
    unique_code     INTEGER NOT NULL CHECK (unique_code BETWEEN 1 AND 9999),
    source          TEXT NOT NULL CHECK (source IN ('otomatis','manual')),
    cancel_reason   TEXT,
    created_by      INTEGER REFERENCES users(id),
    created_at      TEXT NOT NULL
);

-- Every bill of a santri, fee type and period, cancelled ones too.
CREATE INDEX bills_key ON bills(santri_id, fee_type_id, period);
-- A cancelled bill does not count, so that it can be issued again.
CREATE UNIQUE INDEX one_bill_per_period ON bills(santri_id, fee_type_id, period)
    WHERE status <> 'batal';

CREATE UNIQUE INDEX open_bill_code ON bills(unique_code) WHERE status IN ('belum','sebagian');
CREATE INDEX bills_open ON bills(status, period);

CREATE TABLE transfer_proofs (
    id              INTEGER PRIMARY KEY,
    santri_id       INTEGER REFERENCES santri(id) ON DELETE SET NULL,
    guardian_id     INTEGER REFERENCES guardians(id) ON DELETE SET NULL,
    file_name       TEXT NOT NULL, -- only <32 hex>.<ext>
    source          TEXT NOT NULL CHECK (source IN ('manual','wa')),
    status          TEXT NOT NULL DEFAULT 'menunggu'
                    CHECK (status IN ('menunggu','diterima','ditolak')),
    received_amount INTEGER,
    reject_reason   TEXT,
    uploaded_by     INTEGER REFERENCES users(id),
    decided_by      INTEGER REFERENCES users(id),
    decided_at      TEXT,
    created_at      TEXT NOT NULL
);

-- `amount` reduces the bill; `rounding_amount` is the unique-code difference,
-- recorded separately.
CREATE TABLE payments (
    id              INTEGER PRIMARY KEY,
    receipt_no      TEXT UNIQUE NOT NULL,
    bill_id         INTEGER NOT NULL REFERENCES bills(id) ON DELETE RESTRICT,
    amount          INTEGER NOT NULL CHECK (amount > 0),
    rounding_amount INTEGER NOT NULL DEFAULT 0 CHECK (rounding_amount >= 0),
    method          TEXT NOT NULL CHECK (method IN ('tunai','transfer')),
    paid_on         TEXT NOT NULL,
    proof_id        INTEGER REFERENCES transfer_proofs(id),
    form_token      TEXT UNIQUE,
    note            TEXT,
    status          TEXT NOT NULL DEFAULT 'sah' CHECK (status IN ('sah','batal')),
    cancel_reason   TEXT,
    cancelled_by    INTEGER REFERENCES users(id),
    cancelled_at    TEXT,
    received_by     INTEGER NOT NULL REFERENCES users(id),
    created_at      TEXT NOT NULL
);

-- Reports by date, a bill's payments and a proof's payments.
CREATE INDEX payments_paid_on ON payments(paid_on);
CREATE INDEX payments_bill ON payments(bill_id);
CREATE INDEX payments_proof ON payments(proof_id);

CREATE TABLE refunds (
    id          INTEGER PRIMARY KEY,
    santri_id   INTEGER NOT NULL REFERENCES santri(id) ON DELETE RESTRICT,
    proof_id    INTEGER REFERENCES transfer_proofs(id),
    amount      INTEGER NOT NULL CHECK (amount > 0),
    status      TEXT NOT NULL DEFAULT 'harus_dikembalikan'
                CHECK (status IN ('harus_dikembalikan','sudah_dikembalikan')),
    note        TEXT,
    returned_by INTEGER REFERENCES users(id),
    returned_on TEXT,
    created_by  INTEGER REFERENCES users(id),
    created_at  TEXT NOT NULL
);
