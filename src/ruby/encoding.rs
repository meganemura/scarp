//! `Parser::Source::Buffer.reencode_string` and the check `Buffer#source=` makes after it: how
//! the parser gem turns a file's bytes into the source Steep parses. A magic comment on the
//! first line, or on the second after a shebang, names the file's encoding (`Encoding.find`);
//! a UTF-8 BOM means UTF-8. A file in ASCII-8BIT stays as its bytes, and each byte counts as a
//! character. A file in another encoding is converted to UTF-8 (`String#encode`), its magic
//! comment kept. A file without either must be UTF-8.
//!
//! Where Ruby raises an `EncodingError` (bytes invalid in the encoding, a character without a
//! UTF-8 counterpart, a dummy encoding, no converter), Steep keeps no data for the file. Steep
//! leaves its worker on a name `Encoding.find` does not know, which scarp also reads as no data.
//!
//! The conversion tables come from Ruby itself (`script/encoding_tables.rb`), for the
//! single-byte encodings and the Japanese multibyte ones; a source with non-ASCII text in
//! another multibyte encoding is not read (`Unreadable::Unsupported`).
//!
//! The boundary: bytes in, the parser's source out; it knows nothing of the tree.

use super::encoding_tables::{ALIASES, ENCODINGS};

/// How scarp reads text in an encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Utf8,
    Binary,
    UsAscii,
    /// `Encoding#dummy?`: Ruby converts no text from it.
    Dummy,
    /// Ruby has no converter from it to UTF-8.
    NoConverter,
    SingleByte,
    ShiftJis,
    EucJp,
    /// An encoding whose tables scarp does not carry.
    Unsupported,
}

/// One of Ruby's encodings.
pub struct Encoding {
    pub name: &'static str,
    pub kind: Kind,
    pub ascii_compatible: bool,
    /// Offsets of the tables in `encoding_tables.bin`, in 16-bit entries.
    pub single: Option<usize>,
    pub two: Option<usize>,
    pub three: Option<usize>,
}

/// The source the parser gem holds before it turns `\r\n` into `\n`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Buffer {
    /// UTF-8, unless `binary`.
    pub text: Vec<u8>,
    /// The source is ASCII-8BIT: a position counts bytes.
    pub binary: bool,
}

/// Why the parser gem raises on a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unreadable {
    /// An `EncodingError`: Steep keeps no data for the file.
    Encoding,
    /// `Parser::UnknownEncodingInMagicComment`.
    UnknownEncoding(String),
    /// Non-ASCII text in an encoding scarp has no table for.
    Unsupported(&'static str),
}

static TABLES: &[u8] = include_bytes!("encoding_tables.bin");

const UNDEFINED: u16 = 0xFFFF;

fn entry(offset: usize, index: usize) -> u16 {
    let at = (offset + index) * 2;
    u16::from_le_bytes([TABLES[at], TABLES[at + 1]])
}

/// `Encoding.find(name)`, which ignores case.
pub fn find(name: &str) -> Option<&'static Encoding> {
    let key = name.to_ascii_lowercase();
    let i = ALIASES
        .binary_search_by(|(alias, _)| (*alias).cmp(key.as_str()))
        .ok()?;
    ENCODINGS.iter().find(|e| e.name == ALIASES[i].1)
}

/// `reencode_string`, then `source=`'s `valid_encoding?`.
pub fn reencode(code: &[u8]) -> Result<Buffer, Unreadable> {
    let utf8 = |text: &[u8]| -> Result<Buffer, Unreadable> {
        std::str::from_utf8(text).map_err(|_| Unreadable::Encoding)?;
        Ok(Buffer {
            text: text.to_vec(),
            binary: false,
        })
    };
    let Some(name) = recognize_encoding(code) else {
        return utf8(code);
    };
    let encoding = find(&name).ok_or(Unreadable::UnknownEncoding(name))?;
    // `String#encode` returns text of only ASCII bytes as it is when both encodings are
    // ASCII-compatible, with no converter at all.
    if encoding.ascii_compatible && code.is_ascii() && encoding.kind != Kind::Binary {
        return Ok(Buffer {
            text: code.to_vec(),
            binary: false,
        });
    }
    match encoding.kind {
        Kind::Utf8 => utf8(code),
        Kind::Binary => Ok(Buffer {
            text: code.to_vec(),
            binary: true,
        }),
        Kind::UsAscii | Kind::Dummy | Kind::NoConverter => Err(Unreadable::Encoding),
        Kind::Unsupported => Err(Unreadable::Unsupported(encoding.name)),
        Kind::SingleByte | Kind::ShiftJis | Kind::EucJp => decode(code, encoding)
            .map(|text| Buffer {
                text: text.into_bytes(),
                binary: false,
            })
            .ok_or(Unreadable::Encoding),
    }
}

/// `force_encoding(encoding).encode("UTF-8")` through the encoding's tables, `None` where Ruby
/// raises. A byte that is a character alone never leads a longer one in these encodings
/// (`script/encoding_tables.rb` checks it), so the longest match is the only one.
fn decode(code: &[u8], encoding: &Encoding) -> Option<String> {
    let single = encoding.single?;
    let mut out = String::with_capacity(code.len());
    let mut push = |cp: u16| -> Option<()> {
        out.push(char::from_u32(u32::from(cp)).filter(|_| cp != UNDEFINED)?);
        Some(())
    };
    let mut i = 0;
    while i < code.len() {
        let c = code[i];
        let cp = entry(single, usize::from(c));
        if cp != UNDEFINED {
            push(cp)?;
            i += 1;
            continue;
        }
        let next = |k: usize| code.get(i + k).copied();
        match encoding.kind {
            Kind::ShiftJis => {
                let t = next(1)?;
                if !((0x81..=0xFC).contains(&c) && (0x40..=0xFC).contains(&t)) {
                    return None;
                }
                push(entry(
                    encoding.two?,
                    usize::from(c - 0x81) * 189 + usize::from(t - 0x40),
                ))?;
                i += 2;
            }
            Kind::EucJp if c == 0x8F => {
                let (t, u) = (next(1)?, next(2)?);
                if !((0xA1..=0xFE).contains(&t) && (0xA1..=0xFE).contains(&u)) {
                    return None;
                }
                push(entry(
                    encoding.three?,
                    usize::from(t - 0xA1) * 94 + usize::from(u - 0xA1),
                ))?;
                i += 3;
            }
            Kind::EucJp => {
                let t = next(1)?;
                if !((0x8E..=0xFE).contains(&c) && (0xA1..=0xFE).contains(&t)) {
                    return None;
                }
                push(entry(
                    encoding.two?,
                    usize::from(c - 0x8E) * 94 + usize::from(t - 0xA1),
                ))?;
                i += 2;
            }
            _ => return None,
        }
    }
    Some(out)
}

/// `Buffer.recognize_encoding`: the encoding a BOM or a magic comment names. The comment is
/// on the first line, or on the second when the first is a shebang, and must start the line.
pub fn recognize_encoding(code: &[u8]) -> Option<String> {
    if code.is_empty() {
        return None;
    }
    // `/\A(.*)\n?(.*\n)?/`: the first line, and the second only with its newline.
    let first_end = code.iter().position(|&b| b == b'\n').unwrap_or(code.len());
    let first = &code[..first_end];
    let second = code.get(first_end + 1..).and_then(|rest| {
        let end = rest.iter().position(|&b| b == b'\n')?;
        Some(&rest[..=end])
    });
    if first.starts_with(b"\xEF\xBB\xBF") {
        return Some("UTF-8".to_string());
    }
    let line = if first.starts_with(b"#!") {
        second?
    } else {
        first
    };
    if line.first() != Some(&b'#') {
        return None;
    }
    encoding_comment(line)
}

/// `ENCODING_RE`: `/[\s#](en)?coding\s*[:=]\s*(utf8-mac|([A-Za-z0-9_-]+?)(-unix|-dos|-mac)|[A-Za-z0-9_-]+)/x`
/// at its first match in `line`.
fn encoding_comment(line: &[u8]) -> Option<String> {
    let space = |b: u8| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c);
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
    for start in 0..line.len() {
        if !(space(line[start]) || line[start] == b'#') {
            continue;
        }
        let mut i = start + 1;
        if line[i..].starts_with(b"en") && line[i + 2..].starts_with(b"coding") {
            i += 2;
        }
        if !line[i..].starts_with(b"coding") {
            continue;
        }
        i += "coding".len();
        while i < line.len() && space(line[i]) {
            i += 1;
        }
        if !matches!(line.get(i), Some(b':' | b'=')) {
            continue;
        }
        i += 1;
        while i < line.len() && space(line[i]) {
            i += 1;
        }
        let end = i + line[i..].iter().take_while(|&&b| word(b)).count();
        let name = &line[i..end];
        if name.is_empty() {
            continue;
        }
        if name.starts_with(b"utf8-mac") {
            return Some("utf8-mac".to_string());
        }
        // The lazy name before an emacs suffix: the shortest one a suffix follows.
        for k in 1..name.len() {
            for suffix in [&b"-unix"[..], b"-dos", b"-mac"] {
                if name[k..].starts_with(suffix) {
                    return Some(String::from_utf8_lossy(&name[..k]).into_owned());
                }
            }
        }
        return Some(String::from_utf8_lossy(name).into_owned());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_magic_comment_as_the_parser_gem() {
        let name = |s: &str| recognize_encoding(s.as_bytes());
        assert_eq!(name("# encoding: Shift_JIS\n"), Some("Shift_JIS".into()));
        assert_eq!(name("# -*- coding: euc-jp -*-\n"), Some("euc-jp".into()));
        assert_eq!(name("#!/bin/ruby\n# coding: sjis\n"), Some("sjis".into()));
        assert_eq!(name("#!/bin/ruby\n# coding: sjis"), None);
        assert_eq!(name("\n# encoding: sjis\n"), None);
        assert_eq!(name("x = 1 # encoding: sjis\n"), None);
        assert_eq!(name("# coding: shift_jis-unix\n"), Some("shift_jis".into()));
        assert_eq!(name("# coding: utf8-mac\n"), Some("utf8-mac".into()));
        assert_eq!(name("#encoding=binary\n"), Some("binary".into()));
        assert_eq!(name("# vim: fileencoding=latin1\n"), None);
        assert_eq!(name("\u{feff}x = 1\n"), Some("UTF-8".into()));
    }

    #[test]
    fn converts_as_ruby_does() {
        let sjis = b"# encoding: Shift_JIS\nx = \"\x93\xfa\x96\x7b\"\n";
        let buffer = reencode(sjis).unwrap();
        assert!(!buffer.binary);
        assert_eq!(
            String::from_utf8(buffer.text).unwrap(),
            "# encoding: Shift_JIS\nx = \"日本\"\n"
        );
        let euc = b"# encoding: euc-jp\n\"\xc6\xfc\"\n";
        assert!(
            String::from_utf8(reencode(euc).unwrap().text)
                .unwrap()
                .contains('日')
        );
        let latin1 = b"# encoding: iso-8859-1\n\"caf\xe9\"\n";
        assert!(
            String::from_utf8(reencode(latin1).unwrap().text)
                .unwrap()
                .contains("café")
        );
        assert!(reencode(b"# encoding: binary\n\"\xff\"\n").unwrap().binary);
        assert_eq!(reencode(b"x = \"\xff\"\n"), Err(Unreadable::Encoding));
        assert_eq!(
            reencode(b"# encoding: us-ascii\n\"\xff\"\n"),
            Err(Unreadable::Encoding)
        );
        assert_eq!(
            reencode(b"# encoding: utf-16\nx\n"),
            Err(Unreadable::Encoding)
        );
        assert_eq!(
            reencode(b"# encoding: klingon\nx\n"),
            Err(Unreadable::UnknownEncoding("klingon".into()))
        );
        // Text of ASCII bytes alone is not converted at all.
        assert!(reencode(b"# encoding: gbk\nx = 1\n").is_ok());
    }
}
