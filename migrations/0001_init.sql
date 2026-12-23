-- Times are RFC 3339 UTC text, dates are YYYY-MM-DD.

CREATE TABLE pondok_profile (
    id         INTEGER PRIMARY KEY CHECK (id = 1),
    name       TEXT NOT NULL,
    address    TEXT,
    logo_path  TEXT,
    created_at TEXT NOT NULL
);

CREATE TABLE users (
    id            INTEGER PRIMARY KEY,
    username      TEXT UNIQUE NOT NULL COLLATE NOCASE,
    full_name     TEXT NOT NULL,
    password_hash TEXT NOT NULL,
    active        INTEGER NOT NULL DEFAULT 1,
    created_at    TEXT NOT NULL
);

CREATE TABLE user_roles (
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    role    TEXT NOT NULL CHECK (role IN ('admin','bendahara','ustadz')),
    PRIMARY KEY (user_id, role)
);

CREATE TABLE sessions (
    token_hash   TEXT NOT NULL PRIMARY KEY,
    user_id      INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at   TEXT NOT NULL,
    last_seen_at TEXT NOT NULL
);

CREATE TABLE login_attempts (
    id           INTEGER PRIMARY KEY,
    username     TEXT NOT NULL,
    ip           TEXT NOT NULL,
    success      INTEGER NOT NULL,
    attempted_at TEXT NOT NULL
);

CREATE TABLE audit_log (
    id         INTEGER PRIMARY KEY,
    user_id    INTEGER REFERENCES users(id),
    action     TEXT NOT NULL,
    entity     TEXT NOT NULL,
    entity_id  INTEGER,
    detail     TEXT,
    created_at TEXT NOT NULL
);

CREATE TABLE academic_years (
    id         INTEGER PRIMARY KEY,
    name       TEXT UNIQUE NOT NULL COLLATE NOCASE,
    start_date TEXT NOT NULL,
    end_date   TEXT NOT NULL,
    active     INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE classes (
    id   INTEGER PRIMARY KEY,
    name TEXT UNIQUE NOT NULL COLLATE NOCASE
);

CREATE TABLE rooms (
    id   INTEGER PRIMARY KEY,
    name TEXT UNIQUE NOT NULL COLLATE NOCASE
);

CREATE TABLE halaqahs (
    id             INTEGER PRIMARY KEY,
    name           TEXT UNIQUE NOT NULL COLLATE NOCASE,
    ustadz_user_id INTEGER REFERENCES users(id) ON DELETE SET NULL
);

CREATE TABLE santri (
    id         INTEGER PRIMARY KEY,
    nis        TEXT UNIQUE NOT NULL,
    full_name  TEXT NOT NULL,
    gender     TEXT NOT NULL CHECK (gender IN ('L','P')),
    birth_date TEXT,
    address    TEXT,
    class_id   INTEGER REFERENCES classes(id) ON DELETE RESTRICT,
    room_id    INTEGER REFERENCES rooms(id) ON DELETE RESTRICT,
    halaqah_id INTEGER REFERENCES halaqahs(id) ON DELETE RESTRICT,
    status     TEXT NOT NULL DEFAULT 'aktif' CHECK (status IN ('aktif','lulus','keluar')),
    entry_date TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE guardians (
    id            INTEGER PRIMARY KEY,
    full_name     TEXT NOT NULL,
    wa_number     TEXT UNIQUE,
    wa_status     TEXT NOT NULL DEFAULT 'belum'
                  CHECK (wa_status IN ('belum','menunggu','terdaftar','berhenti')),
    opt_in_method TEXT,
    opt_in_at     TEXT,
    created_at    TEXT NOT NULL
);

CREATE TABLE santri_guardians (
    santri_id   INTEGER NOT NULL REFERENCES santri(id) ON DELETE CASCADE,
    guardian_id INTEGER NOT NULL REFERENCES guardians(id) ON DELETE CASCADE,
    relation    TEXT NOT NULL,
    is_primary  INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (santri_id, guardian_id)
);

CREATE UNIQUE INDEX one_primary_guardian ON santri_guardians(santri_id) WHERE is_primary = 1;

CREATE TABLE import_mappings (
    signature  TEXT NOT NULL PRIMARY KEY,
    mapping    TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
