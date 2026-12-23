use std::io::Write;

use openrustsimponpes::import::ImportError;
use openrustsimponpes::import::parse::{self, RawTable};
use rust_xlsxwriter::{ExcelDateTime, Format, Workbook};

const LIMIT: usize = 5 * 1024 * 1024;

fn fixture(name: &str) -> Vec<u8> {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(path).expect("fixture")
}

fn read_fixture(name: &str) -> RawTable {
    parse::read(&fixture(name), name).expect("readable fixture")
}

fn csv(text: &str) -> RawTable {
    parse::read(text.as_bytes(), "data.csv").expect("readable csv")
}

/// Writes `tests/fixtures/santri.xlsx`. The file is committed; run this only to
/// change its contents:
/// `cargo test --test t09_import_parse -- --ignored generate_xlsx_fixture`
#[test]
#[ignore = "writes the committed fixture"]
fn generate_xlsx_fixture() {
    let mut book = Workbook::new();
    let date_format = Format::new().set_num_format("dd/mm/yyyy");
    let datetime_format = Format::new().set_num_format("dd/mm/yyyy hh:mm");

    let sheet = book.add_worksheet();
    let headers = ["NIS", "Nama", "Tanggal Lahir", "Berat", "Aktif"];
    for (col, header) in headers.iter().enumerate() {
        sheet.write(0, col as u16, *header).unwrap();
    }

    sheet.write(1, 0, 12345).unwrap();
    sheet.write(1, 1, "  Ahmad Fauzi  ").unwrap();
    let date = ExcelDateTime::from_ymd(2010, 3, 5).unwrap();
    sheet.write_with_format(1, 2, &date, &date_format).unwrap();
    sheet.write(1, 3, 40.5).unwrap();
    sheet.write(1, 4, true).unwrap();

    // Row 3 is left empty on purpose.
    sheet.write(3, 0, 2_024_000_123_i64).unwrap();
    sheet.write(3, 1, "Siti Aminah").unwrap();
    let datetime = ExcelDateTime::from_ymd(2011, 12, 31)
        .unwrap()
        .and_hms(23, 30, 0)
        .unwrap();
    sheet
        .write_with_format(3, 2, &datetime, &datetime_format)
        .unwrap();
    sheet.write(3, 3, 38).unwrap();
    sheet.write(3, 4, false).unwrap();

    sheet.write(4, 0, "00123").unwrap();
    sheet.write(4, 1, "Budi").unwrap();

    let other = book.add_worksheet();
    other.write(0, 0, "bukan data santri").unwrap();

    let path = format!("{}/tests/fixtures/santri.xlsx", env!("CARGO_MANIFEST_DIR"));
    book.save(path).unwrap();
}

#[test]
fn csv_comma() {
    let table = read_fixture("santri_koma.csv");
    assert_eq!(table.headers, ["nis", "nama", "jenis_kelamin", "alamat"]);
    assert_eq!(table.rows.len(), 3);
    assert_eq!(
        table.rows[0],
        ["00123", "Ahmad Fauzi", "L", "Jl. Melati No. 1, Bandung"]
    );
    assert_eq!(table.rows[2], ["00125", "Budi Santoso", "L", ""]);
}

#[test]
fn csv_semicolon_with_bom() {
    let table = read_fixture("santri_titikkoma_bom.csv");
    assert_eq!(table.headers, ["NIS", "Nama", "Jenis Kelamin", "Alamat"]);
    assert_eq!(table.rows.len(), 2);
    assert_eq!(
        table.rows[0],
        ["00123", "Ahmad Fauzi", "L", "Jl. Melati, No. 1"]
    );
}

#[test]
fn delimiter_ignores_quoted_header_text() {
    let table = csv("\"Nama, lengkap, santri\";NIS\nAhmad;1\n");
    assert_eq!(table.headers, ["Nama, lengkap, santri", "NIS"]);
    assert_eq!(table.rows, [["Ahmad", "1"]]);
}

#[test]
fn delimiter_comes_from_the_header_line() {
    // Separator-only and blank lines before the header do not count.
    let table = csv(",,,\r\n\r\nnis;nama\r\n1;Ahmad\r\n");
    assert_eq!(table.headers, ["nis", "nama"]);
    assert_eq!(table.rows, [["1", "Ahmad"]]);

    // Doubled quotes stay inside the quoted field.
    let table = csv("\"a \"\"b,c,d\"\"\";e\n1;2\n");
    assert_eq!(table.headers, ["a \"b,c,d\"", "e"]);
}

#[test]
fn nis_leading_zero_kept() {
    assert_eq!(read_fixture("santri_koma.csv").rows[0][0], "00123");
    assert_eq!(read_fixture("santri.xlsx").rows[2][0], "00123");
}

#[test]
fn xlsx_numeric_cells_as_text() {
    let table = read_fixture("santri.xlsx");
    assert_eq!(
        table.headers,
        ["NIS", "Nama", "Tanggal Lahir", "Berat", "Aktif"]
    );
    assert_eq!(table.rows.len(), 3);
    assert_eq!(table.rows[0][0], "12345");
    assert_eq!(table.rows[0][1], "Ahmad Fauzi");
    assert_eq!(table.rows[0][3], "40.5");
    assert_eq!(table.rows[0][4], "TRUE");
    assert_eq!(table.rows[1][0], "2024000123");
    assert_eq!(table.rows[1][3], "38");
    assert_eq!(table.rows[1][4], "FALSE");
    assert_eq!(table.rows[2], ["00123", "Budi", "", "", ""]);
}

#[test]
fn xlsx_date_cell_to_iso() {
    let table = read_fixture("santri.xlsx");
    assert_eq!(table.rows[0][2], "2010-03-05");
    assert_eq!(table.rows[1][2], "2011-12-31");
}

const LEGACY_EXCEL: &str =
    "File Excel lama (.xls) tidak didukung. Simpan ulang sebagai .xlsx lalu unggah lagi.";

/// The first bytes of an OLE compound file, the container of .xls.
const CFB_SIGNATURE: &[u8] = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1";

fn assert_legacy_excel(bytes: &[u8], name: &str) {
    let error = parse::read(bytes, name).unwrap_err();
    assert!(
        matches!(error, ImportError::LegacyExcel),
        "{name}: {error:?}"
    );
    assert_eq!(error.to_string(), LEGACY_EXCEL);
}

#[test]
fn xls_extension_is_not_accepted() {
    assert_legacy_excel(&fixture("santri.xlsx"), "DATA SANTRI.XLS");
    assert_legacy_excel(b"bukan excel", "data.xls");
}

#[test]
fn xls_content_is_not_accepted_under_any_name() {
    for name in ["data.xlsx", "data.csv", "data.pdf", "data"] {
        assert_legacy_excel(CFB_SIGNATURE, name);
    }
}

#[test]
fn xlsx_error_cell_is_empty() {
    let mut book = Workbook::new();
    let sheet = book.add_worksheet();
    sheet.write(0, 0, "NIS").unwrap();
    sheet.write(0, 1, "Nama").unwrap();
    sheet.write(1, 0, "1").unwrap();
    sheet
        .write_formula(
            1,
            1,
            rust_xlsxwriter::Formula::new("=1/0").set_result("#DIV/0!"),
        )
        .unwrap();
    let bytes = book.save_to_buffer().unwrap();

    let table = parse::read(&bytes, "data.xlsx").unwrap();
    assert_eq!(table.rows, [["1", ""]]);
}

#[test]
fn empty_rows_skipped() {
    let table = csv("\n;;\nnis;nama\n\n1;Ahmad\n ; \n;;\n2;Budi\n\n");
    assert_eq!(table.headers, ["nis", "nama"]);
    assert_eq!(table.rows, [["1", "Ahmad"], ["2", "Budi"]]);
}

#[test]
fn rows_match_header_width() {
    let table = csv("nis,nama,alamat\n1\n2,Budi,Bogor,,\n3,Cici,Depok,lebih\n");
    assert_eq!(
        table.rows,
        [
            ["1", "", ""],
            ["2", "Budi", "Bogor"],
            ["3", "Cici", "Depok"]
        ]
    );
}

#[test]
fn duplicate_and_empty_headers_kept() {
    let table = csv(" nama ,,nama\na,b,c\n");
    assert_eq!(table.headers, ["nama", "", "nama"]);
    assert_eq!(table.rows, [["a", "b", "c"]]);
}

#[test]
fn windows_1252_csv_decoded() {
    let table = parse::read(b"nama;alamat\nAndr\xe9;Jl. \x93Damai\x94\n", "data.csv").unwrap();
    assert_eq!(table.rows, [["Andr\u{e9}", "Jl. \u{201c}Damai\u{201d}"]]);
}

#[test]
fn file_too_large() {
    let mut bytes = b"nis\n".to_vec();
    bytes.resize(LIMIT, b'1');
    assert!(parse::read(&bytes, "data.csv").is_ok());

    bytes.push(b'1');
    let error = parse::read(&bytes, "data.csv").unwrap_err();
    assert!(matches!(error, ImportError::TooLarge));
    assert_eq!(error.to_string(), "File terlalu besar (maksimal 5 MB)");
}

#[test]
fn unsupported_extension() {
    for name in ["data.pdf", "data", "csv"] {
        let error = parse::read(b"nis\n1\n", name).unwrap_err();
        assert!(matches!(error, ImportError::Unsupported), "{name}");
        assert_eq!(
            error.to_string(),
            "Format file tidak didukung. Gunakan CSV atau Excel (.xlsx)"
        );
    }
}

#[test]
fn unreadable_file() {
    for (bytes, name) in [
        (&b"bukan excel"[..], "data.xlsx"),
        (&b"PK\x03\x04\x00\x00\x00\x00"[..], "data.csv"),
    ] {
        let error = parse::read(bytes, name).unwrap_err();
        assert!(matches!(error, ImportError::Unreadable), "{name}");
        assert_eq!(
            error.to_string(),
            "File tidak bisa dibaca. Pastikan formatnya CSV atau Excel (.xlsx)."
        );
    }
}

#[test]
fn file_without_header_row() {
    let empty_book = {
        let mut book = Workbook::new();
        book.add_worksheet();
        book.save_to_buffer().unwrap()
    };
    for (bytes, name) in [
        (Vec::new(), "data.csv"),
        (b"\xef\xbb\xbf\n;;\n \n".to_vec(), "data.csv"),
        (empty_book, "data.xlsx"),
    ] {
        let error = parse::read(&bytes, name).unwrap_err();
        assert!(matches!(error, ImportError::NoHeader), "{name}");
        assert_eq!(
            error.to_string(),
            "File kosong atau tidak punya baris judul."
        );
    }
}

#[test]
fn signature_stable() {
    let signature = csv("NIS ;Nama\n").signature();
    assert_eq!(signature, csv("nis;nama\n").signature());
    assert_eq!(signature, csv("Nis,NAMA\n1,a\n").signature());
    assert_ne!(signature, csv("nama;nis\n").signature());
    // SHA-256 of "nis|nama".
    assert_eq!(
        signature,
        "6f7eb5a6578871643e64ebb8d1839efacd37942e747cdbc77f1dba83be10e979"
    );
}

const TOO_MANY_CELLS: &str =
    "File terlalu besar untuk diimpor (maksimal 10.000 baris dan 100 kolom)";

fn assert_too_many_cells(bytes: &[u8], name: &str) {
    let error = parse::read(bytes, name).unwrap_err();
    assert!(
        matches!(error, ImportError::TooManyCells),
        "{name}: {error:?}"
    );
    assert_eq!(error.to_string(), TOO_MANY_CELLS);
}

const ARCHIVE_TOO_LARGE: &str =
    "Isi file Excel terlalu besar setelah dibuka. Simpan ulang file lalu coba lagi.";

fn assert_archive_too_large(bytes: &[u8]) {
    let error = parse::read(bytes, "data.xlsx").unwrap_err();
    assert!(matches!(error, ImportError::ArchiveTooLarge), "{error:?}");
    assert_eq!(error.to_string(), ARCHIVE_TOO_LARGE);
}

/// A workbook with a text value in each of the given (row, column) cells.
fn workbook(cells: &[(u32, u16)]) -> Vec<u8> {
    let mut book = Workbook::new();
    let sheet = book.add_worksheet();
    for &(row, col) in cells {
        sheet.write(row, col, "x").unwrap();
    }
    book.save_to_buffer().unwrap()
}

#[test]
fn csv_column_limit() {
    let header = |columns: usize| format!("{}\n1\n", vec!["h"; columns].join(","));
    assert_eq!(csv(&header(100)).headers.len(), 100);
    assert_too_many_cells(header(101).as_bytes(), "data.csv");

    // A very wide header is rejected before any short row is padded to it.
    let wide = format!("nis{}\n{}", ",".repeat(1_000_000), "1\n".repeat(2_000_000));
    assert_too_many_cells(wide.as_bytes(), "data.csv");
}

#[test]
fn csv_row_limit() {
    // Empty rows do not count.
    let text = |rows: usize| format!("nis\n\n{}", "1\n\n".repeat(rows));
    assert_eq!(csv(&text(10_000)).rows.len(), 10_000);
    assert_too_many_cells(text(10_001).as_bytes(), "data.csv");
}

#[test]
fn xlsx_limits() {
    let table = parse::read(&workbook(&[(0, 0), (10_000, 99)]), "data.xlsx").unwrap();
    assert_eq!(table.headers.len(), 100);
    assert_eq!(table.rows.len(), 1);

    for far in [
        (10_001, 0),
        (0, 100),
        (199_999, 0),
        (0, 499),
        (1_048_575, 16_383),
    ] {
        assert_too_many_cells(&workbook(&[(0, 0), far]), "data.xlsx");
    }
}

#[test]
fn xlsx_formatted_empty_cells_are_ignored() {
    let mut book = Workbook::new();
    let sheet = book.add_worksheet();
    sheet.write(0, 0, "nis").unwrap();
    sheet.write(1, 0, "1").unwrap();
    sheet
        .write_blank(199_999, 499, &Format::new().set_bold())
        .unwrap();
    sheet.write(200_000, 500, "   ").unwrap();
    let bytes = book.save_to_buffer().unwrap();

    let table = parse::read(&bytes, "data.xlsx").unwrap();
    assert_eq!(table.headers, ["nis"]);
    assert_eq!(table.rows, [["1"]]);
}

#[test]
fn xlsx_table_need_not_start_at_a1() {
    let mut book = Workbook::new();
    let sheet = book.add_worksheet();
    sheet.write(2, 1, "nis").unwrap();
    sheet.write(2, 3, "nama").unwrap();
    // A value left of the first header widens the table.
    sheet.write(3, 0, "a").unwrap();
    sheet.write(3, 1, "1").unwrap();
    sheet.write(5, 3, "Budi").unwrap();
    let bytes = book.save_to_buffer().unwrap();

    let table = parse::read(&bytes, "data.xlsx").unwrap();
    assert_eq!(table.headers, ["", "nis", "", "nama"]);
    assert_eq!(table.rows, [["a", "1", "", ""], ["", "", "", "Budi"]]);
}

#[test]
fn bom_removed_before_windows_1252_fallback() {
    let table = parse::read(b"\xef\xbb\xbfnama\nAndr\xe9\n", "data.csv").unwrap();
    assert_eq!(table.headers, ["nama"]);
    assert_eq!(table.rows, [["Andr\u{e9}"]]);
}

/// One BIFF8 record.
fn record(kind: u16, data: &[u8]) -> Vec<u8> {
    let length = u16::try_from(data.len()).unwrap();
    [&kind.to_le_bytes(), &length.to_le_bytes(), data].concat()
}

/// A cell record holding a number.
fn xls_number(row: u16, column: u16, value: f64) -> Vec<u8> {
    let mut data = [row, column, 0].map(u16::to_le_bytes).concat();
    data.extend(value.to_le_bytes());
    record(0x0203, &data)
}

/// A cell record holding a short ASCII text.
fn xls_label(row: u16, column: u16, text: &str) -> Vec<u8> {
    let mut data = [row, column, 0, text.len() as u16]
        .map(u16::to_le_bytes)
        .concat();
    data.push(0);
    data.extend(text.bytes());
    record(0x0204, &data)
}

/// A minimal legacy .xls file with one worksheet made of the given records.
fn xls(cells: &[Vec<u8>]) -> Vec<u8> {
    let bof = |kind: u16| {
        let mut data = [0x0600, kind].map(u16::to_le_bytes).concat();
        data.resize(16, 0);
        record(0x0809, &data)
    };
    let end = record(0x000A, &[]);
    // BoundSheet8: offset of the sheet, flags, then the name "S".
    let sheet = |offset: u32| {
        let mut data = offset.to_le_bytes().to_vec();
        data.extend([0, 0, 1, 0, b'S']);
        record(0x0085, &data)
    };
    let globals_length = bof(5).len() + sheet(0).len() + end.len();
    let stream = [
        bof(5),
        sheet(globals_length as u32),
        end.clone(),
        bof(0x10),
        cells.concat(),
        end,
    ]
    .concat();

    let mut file =
        cfb::CompoundFile::create_with_version(cfb::Version::V3, std::io::Cursor::new(Vec::new()))
            .unwrap();
    file.create_stream("/Workbook")
        .unwrap()
        .write_all(&stream)
        .unwrap();
    file.flush().unwrap();
    file.into_inner().into_inner()
}

#[test]
fn crafted_xls_files_are_not_opened() {
    let header = xls_label(0, 0, "nis");
    // The second one spans 98 million cells, which calamine would allocate.
    for far in [xls_number(1, 0, 1.0), xls_number(65_535, 1_500, 1.0)] {
        let bytes = xls(&[header.clone(), far]);
        assert_legacy_excel(&bytes, "data.xls");
        assert_legacy_excel(&bytes, "data.xlsx");
    }
}

#[test]
fn xlsx_text_limit() {
    // Excel stores a repeated text once, so a tiny file can hold a lot of it.
    let mut seed = 1_u32;
    let text: String = (0..32_767)
        .map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            char::from(b'0' + (seed >> 26) as u8)
        })
        .collect();
    let repeated = |rows: u32| {
        let mut book = Workbook::new();
        let sheet = book.add_worksheet();
        for row in 0..rows {
            for column in 0..100 {
                sheet.write(row, column, &text).unwrap();
            }
        }
        book.save_to_buffer().unwrap()
    };
    // 600 cells are just under 20 MB of text, 700 are over.
    assert!(parse::read(&repeated(6), "data.xlsx").is_ok());
    assert_too_many_cells(&repeated(7), "data.xlsx");
}

/// A deflated zip with one entry per given content.
fn zip_of(entries: &[&[u8]]) -> Vec<u8> {
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (index, content) in entries.iter().enumerate() {
        writer.start_file(format!("{index}.xml"), options).unwrap();
        writer.write_all(content).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

#[test]
fn xlsx_highly_compressed_entry_rejected() {
    // One repeated byte deflates at about 1030:1.
    let bytes = zip_of(&[b"<sheet/>", &vec![b' '; 10_000_000]]);
    assert_archive_too_large(&bytes);
}

#[test]
fn xlsx_formatting_that_compresses_well_is_accepted() {
    // Far beyond 100:1, as long runs of formatted empty cells are.
    let content = "<c r=\"A1\" s=\"1\"/>".repeat(100_000);
    let bytes = zip_of(&[content.as_bytes()]);
    let ratio = content.len() / bytes.len();
    assert!((150..900).contains(&ratio), "{ratio}");
    // Not a workbook, but it gets past the size check.
    assert!(matches!(
        parse::read(&bytes, "data.xlsx"),
        Err(ImportError::Unreadable)
    ));
}

#[test]
fn xlsx_unpacked_size_limit() {
    // Compresses about 25:1, within the ratio limit.
    let content: Vec<u8> = (0..130_000)
        .flat_map(|line| format!("{}{line:08}", "x".repeat(200)).into_bytes())
        .collect();
    let half = content.len() / 2;
    assert!(content.len() > 25 * 1024 * 1024 && content.len() < 50 * 1024 * 1024);

    let under = zip_of(&[&content]);
    // Not a workbook, but it gets past the size check.
    assert!(matches!(
        parse::read(&under, "data.xlsx"),
        Err(ImportError::Unreadable)
    ));
    let over = zip_of(&[&content, &content[..half], &content[..half]]);
    assert!(over.len() < LIMIT);
    assert_archive_too_large(&over);
}

#[test]
fn xlsx_understated_entry_size_is_not_read_past() {
    let mut book = Workbook::new();
    let sheet = book.add_worksheet();
    sheet.write(0, 0, "nis").unwrap();
    sheet.write(1, 0, "1".repeat(10_000)).unwrap();
    let mut bytes = book.save_to_buffer().unwrap();
    let size = zip::ZipArchive::new(std::io::Cursor::new(&bytes))
        .unwrap()
        .by_name("xl/sharedStrings.xml")
        .unwrap()
        .size() as u32;
    // Declare 100 bytes in both the local and the central header.
    let mut patched = 0;
    for at in 0..bytes.len() - 4 {
        if bytes[at..at + 4] == size.to_le_bytes() {
            bytes[at..at + 4].copy_from_slice(&100_u32.to_le_bytes());
            patched += 1;
        }
    }
    assert_eq!(patched, 2);

    let error = parse::read(&bytes, "data.xlsx").unwrap_err();
    assert!(matches!(error, ImportError::Unreadable), "{error:?}");
}

#[test]
fn xlsx_full_size_santri_list_accepted() {
    // Repetitive data, as a real list is, must not look like a bomb.
    let mut book = Workbook::new();
    let sheet = book.add_worksheet();
    let bold = Format::new().set_bold();
    for row in 0..=10_000 {
        for column in 0..12 {
            sheet.write(row, column, "Bandung").unwrap();
        }
        for column in 12..20 {
            sheet.write_blank(row, column, &bold).unwrap();
        }
    }
    let bytes = book.save_to_buffer().unwrap();

    let table = parse::read(&bytes, "data.xlsx").unwrap();
    assert_eq!(table.rows.len(), 10_000);
}

#[test]
fn csv_rows_keep_their_line_numbers() {
    // Blank and separator-only lines above the header and between the rows,
    // with every kind of line ending.
    for eol in ["\n", "\r\n", "\r"] {
        let lines = ["", ";;", "NIS;Nama", "1;A", "", ";", "", "2;B", "3;C", ""];
        let table = csv(&lines.join(eol));
        assert_eq!(table.row_numbers, [4, 8, 9], "{eol:?}");
        assert_eq!(table.rows.len(), 3);
    }
    // A cell over two lines counts as two lines of the file.
    let table = csv("\nNIS,Nama\n\n1,\"A\n\nB\"\n\n2,C\n");
    assert_eq!(table.row_numbers, [4, 8]);
}

#[test]
fn xlsx_rows_keep_their_sheet_numbers() {
    let mut book = Workbook::new();
    let sheet = book.add_worksheet();
    // Rows 1 and 2 are empty, and so is row 5.
    sheet.write(2, 0, "NIS").unwrap();
    sheet.write(3, 0, "1").unwrap();
    sheet.write(5, 0, "2").unwrap();
    let table = parse::read(&book.save_to_buffer().unwrap(), "a.xlsx").unwrap();
    assert_eq!(table.headers, ["NIS"]);
    assert_eq!(table.row_numbers, [4, 6]);
}
