//! The example photos of transfers: a slip as a cash machine prints it, drawn
//! here as a small PNG.

use super::seed::{ACCOUNT_NUMBER, PONDOK};
use crate::finance::money;

const WIDTH: usize = 432;
const MARGIN: usize = 18;
/// Dots around and between the lines, for text of size 1.
const GAP: usize = 4;

/// The characters from the space to `Z`, five columns each, the top row in the
/// lowest bit.
#[rustfmt::skip]
const FONT: [[u8; 5]; 59] = [
    [0, 0, 0, 0, 0], [0, 0, 95, 0, 0], [0, 7, 0, 7, 0], [20, 127, 20, 127, 20],
    [36, 42, 127, 42, 18], [35, 19, 8, 100, 98], [54, 73, 86, 32, 80], [0, 8, 7, 3, 0],
    [0, 28, 34, 65, 0], [0, 65, 34, 28, 0], [42, 28, 127, 28, 42], [8, 8, 62, 8, 8],
    [0, 128, 112, 48, 0], [8, 8, 8, 8, 8], [0, 0, 96, 96, 0], [32, 16, 8, 4, 2],
    [62, 81, 73, 69, 62], [0, 66, 127, 64, 0], [114, 73, 73, 73, 70], [33, 65, 73, 77, 51],
    [24, 20, 18, 127, 16], [39, 69, 69, 69, 57], [60, 74, 73, 73, 49], [65, 33, 17, 9, 7],
    [54, 73, 73, 73, 54], [70, 73, 73, 41, 30], [0, 0, 20, 0, 0], [0, 64, 52, 0, 0],
    [0, 8, 20, 34, 65], [20, 20, 20, 20, 20], [0, 65, 34, 20, 8], [2, 1, 89, 9, 6],
    [62, 65, 93, 89, 78], [124, 18, 17, 18, 124], [127, 73, 73, 73, 54], [62, 65, 65, 65, 34],
    [127, 65, 65, 65, 62], [127, 73, 73, 73, 65], [127, 9, 9, 9, 1], [62, 65, 65, 81, 115],
    [127, 8, 8, 8, 127], [0, 65, 127, 65, 0], [32, 64, 65, 63, 1], [127, 8, 20, 34, 65],
    [127, 64, 64, 64, 64], [127, 2, 28, 2, 127], [127, 4, 8, 16, 127], [62, 65, 65, 65, 62],
    [127, 9, 9, 9, 6], [62, 65, 81, 33, 94], [127, 9, 25, 41, 70], [38, 73, 73, 73, 50],
    [3, 1, 127, 1, 3], [63, 64, 64, 64, 63], [31, 32, 64, 32, 31], [63, 64, 56, 64, 63],
    [99, 20, 8, 20, 99], [3, 4, 120, 4, 3], [97, 89, 73, 77, 67],
];

/// A line of a slip.
struct Line<'a> {
    /// How many dots of the picture one dot of a letter takes.
    size: usize,
    left: &'a str,
    /// At the right edge. Without it, `left` is centred.
    right: &'a str,
}

/// The slip of a transfer to the example pondok. Without an amount its lower
/// part is missing.
pub fn transfer(date: &str, clock: &str, from: &str, amount: Option<i64>) -> Vec<u8> {
    let amount = amount.map(money::format_rupiah);
    let line = |size, left, right| Line { size, left, right };
    let mut lines = vec![
        line(3, "BANK SYARIAH CONTOH", ""),
        line(2, "CONTOH, BUKAN BUKTI ASLI", ""),
        line(2, "TANGGAL", date),
        line(2, "JAM", clock),
        line(2, "DARI", from),
        line(2, "KE REKENING", ACCOUNT_NUMBER),
        line(2, "A.N.", PONDOK),
    ];
    if let Some(amount) = &amount {
        lines.push(line(2, "JUMLAH", ""));
        lines.push(line(5, amount, ""));
        lines.push(line(3, "TRANSFER BERHASIL", ""));
    }
    slip(&lines)
}

/// Draws the lines below each other, in capitals, as a PNG.
fn slip(lines: &[Line]) -> Vec<u8> {
    let height = |line: &Line| (7 + 2 * GAP) * line.size;
    let rows = 2 * MARGIN + lines.iter().map(height).sum::<usize>();
    // One bit for each dot, and before each row the number of its filter.
    let stride = 1 + WIDTH.div_ceil(8);
    let mut dots = vec![0; stride * rows];
    let mut top = MARGIN;
    for line in lines {
        let width = |text: &str| (text.chars().count() * 6 * line.size).saturating_sub(line.size);
        let y = top + GAP * line.size;
        if line.right.is_empty() {
            let x = WIDTH.saturating_sub(width(line.left)) / 2;
            write(&mut dots, stride, (x, y), line.size, line.left);
        } else {
            write(&mut dots, stride, (MARGIN, y), line.size, line.left);
            let x = (WIDTH - MARGIN).saturating_sub(width(line.right));
            write(&mut dots, stride, (x, y), line.size, line.right);
        }
        top += height(line);
    }
    png(rows, &dots)
}

fn write(dots: &mut [u8], stride: usize, at: (usize, usize), size: usize, text: &str) {
    for (index, letter) in text.to_ascii_uppercase().bytes().enumerate() {
        let known = usize::from(letter).checked_sub(32);
        let Some(columns) = known.and_then(|known| FONT.get(known)) else {
            continue;
        };
        for (column, bits) in columns.iter().enumerate() {
            for row in (0..8).filter(|row| bits >> row & 1 == 1) {
                let left = at.0 + (index * 6 + column) * size;
                for x in (left..left + size).filter(|&x| x < WIDTH) {
                    for y in at.1 + row * size..at.1 + (row + 1) * size {
                        dots[y * stride + 1 + x / 8] |= 128 >> (x % 8);
                    }
                }
            }
        }
    }
}

/// Dark ink on paper. The dots are not compressed, which would take a library.
fn png(rows: usize, dots: &[u8]) -> Vec<u8> {
    let mut file = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = Vec::new();
    header.extend((WIDTH as u32).to_be_bytes());
    header.extend((rows as u32).to_be_bytes());
    // One bit for each dot, from a palette.
    header.extend([1, 3, 0, 0, 0]);
    chunk(&mut file, b"IHDR", &header);
    chunk(&mut file, b"PLTE", &[250, 248, 240, 38, 38, 46]);
    let mut data = vec![0x78, 0x01];
    let mut blocks = dots.chunks(0xffff).peekable();
    while let Some(block) = blocks.next() {
        let length = block.len() as u16;
        data.push(blocks.peek().is_none().into());
        data.extend(length.to_le_bytes());
        data.extend((!length).to_le_bytes());
        data.extend(block);
    }
    data.extend(adler32(dots).to_be_bytes());
    chunk(&mut file, b"IDAT", &data);
    chunk(&mut file, b"IEND", &[]);
    file
}

fn chunk(file: &mut Vec<u8>, name: &[u8; 4], data: &[u8]) {
    file.extend((data.len() as u32).to_be_bytes());
    let start = file.len();
    file.extend(name);
    file.extend(data);
    let sum = crc32(&file[start..]);
    file.extend(sum.to_be_bytes());
}

fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0, |sum, &byte| {
        (0..8).fold(sum ^ u32::from(byte), |sum, _| {
            (sum >> 1) ^ (0xedb8_8320 * (sum & 1))
        })
    })
}

fn adler32(bytes: &[u8]) -> u32 {
    let (a, b) = bytes.iter().fold((1, 0), |(a, b), &byte| {
        let a = (a + u32::from(byte)) % 65521;
        (a, (b + a) % 65521)
    });
    b << 16 | a
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sums_are_those_of_the_standards() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        assert_eq!(adler32(b"Wikipedia"), 0x11e6_0398);
    }

    #[test]
    fn a_text_that_is_too_long_is_cut() {
        let line = Line {
            size: 3,
            left: "Abdurrahman Wahid Kurniawan é ~ Hidayatullah",
            right: "",
        };
        assert!(slip(&[line]).starts_with(b"\x89PNG"));
    }
}
