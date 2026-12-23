-- Hafalan (tahfidz). Times are RFC 3339 UTC text, dates are local YYYY-MM-DD.
-- The memorisation order is the `hafalan_order` row of `app_settings`.

-- Types and grades are never deleted, only deactivated.
CREATE TABLE setoran_types (
    id       INTEGER PRIMARY KEY,
    name     TEXT NOT NULL UNIQUE COLLATE NOCASE CHECK (length(name) BETWEEN 1 AND 40),
    adds     INTEGER NOT NULL CHECK (adds IN (0,1)), -- adds to the santri's hafalan
    active   INTEGER NOT NULL DEFAULT 1 CHECK (active IN (0,1)),
    position INTEGER NOT NULL
);

CREATE TABLE setoran_grades (
    id       INTEGER PRIMARY KEY,
    name     TEXT NOT NULL UNIQUE COLLATE NOCASE CHECK (length(name) BETWEEN 1 AND 40),
    counts   INTEGER NOT NULL CHECK (counts IN (0,1)), -- counted in the total
    active   INTEGER NOT NULL DEFAULT 1 CHECK (active IN (0,1)),
    position INTEGER NOT NULL
);

INSERT INTO setoran_grades(name, counts, position) VALUES
    ('Mumtaz', 1, 1),
    ('Jayyid', 1, 2),
    ('Maqbul', 1, 3),
    ('Ulang', 0, 4);

CREATE TABLE setoran (
    id             INTEGER PRIMARY KEY,
    santri_id      INTEGER NOT NULL REFERENCES santri(id) ON DELETE RESTRICT,
    recorded_on    TEXT NOT NULL,
    ustadz_user_id INTEGER NOT NULL REFERENCES users(id),
    type_id        INTEGER NOT NULL REFERENCES setoran_types(id),
    start_surah    INTEGER NOT NULL CHECK (start_surah BETWEEN 1 AND 114),
    start_ayah     INTEGER NOT NULL CHECK (start_ayah >= 1),
    end_surah      INTEGER NOT NULL CHECK (end_surah BETWEEN 1 AND 114),
    end_ayah       INTEGER NOT NULL CHECK (end_ayah >= 1),
    grade_id       INTEGER NOT NULL REFERENCES setoran_grades(id),
    note           TEXT,
    status         TEXT NOT NULL DEFAULT 'sah' CHECK (status IN ('sah','batal')),
    cancel_reason  TEXT,
    cancelled_by   INTEGER REFERENCES users(id),
    cancelled_at   TEXT,
    form_token     TEXT UNIQUE,
    created_at     TEXT NOT NULL
);

-- A santri's history, and everything recorded in a period.
CREATE INDEX setoran_santri ON setoran(santri_id, recorded_on, id);
CREATE INDEX setoran_recorded_on ON setoran(recorded_on);
