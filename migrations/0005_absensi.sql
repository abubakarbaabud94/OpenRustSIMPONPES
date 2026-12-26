-- Attendance at the congregational prayers. Dates are local YYYY-MM-DD.
-- The prayers taken are the `attendance_prayers` row of `app_settings`.

-- The ustadz who take it, for the boys (L) or the girls (P).
CREATE TABLE attendance_officers (
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    part    TEXT NOT NULL CHECK (part IN ('L','P')),
    PRIMARY KEY (user_id, part)
);

-- One prayer of one day. No sheet means that nobody took it.
CREATE TABLE attendance_sheets (
    id         INTEGER PRIMARY KEY,
    held_on    TEXT NOT NULL,
    prayer     TEXT NOT NULL
               CHECK (prayer IN ('tahajud','subuh','duha','zuhur','asar','magrib','isya')),
    part       TEXT NOT NULL CHECK (part IN ('L','P')),
    version    INTEGER NOT NULL DEFAULT 1, -- one more with every change
    created_by INTEGER NOT NULL REFERENCES users(id),
    created_at TEXT NOT NULL,
    updated_by INTEGER NOT NULL REFERENCES users(id),
    updated_at TEXT NOT NULL,
    UNIQUE (held_on, prayer, part)
);

-- Everybody who was on the list, also those present: some hundred thousand rows
-- a year, so they are kept small.
-- status: 0 hadir, 1 masbuk, 2 izin, 3 sakit, 4 haid, 5 alpa
CREATE TABLE attendance_entries (
    sheet_id  INTEGER NOT NULL REFERENCES attendance_sheets(id) ON DELETE CASCADE,
    santri_id INTEGER NOT NULL REFERENCES santri(id) ON DELETE RESTRICT,
    room_id   INTEGER REFERENCES rooms(id) ON DELETE SET NULL, -- at that time
    status    INTEGER NOT NULL CHECK (status BETWEEN 0 AND 5),
    PRIMARY KEY (sheet_id, santri_id)
) WITHOUT ROWID;
