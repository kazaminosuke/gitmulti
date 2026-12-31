//! Opens compressed files in memory, so that the secret scanner sees what is inside.
//!
//! Nothing is written under a name from an archive and links are never followed: the caller gets
//! bytes and a label. Formats are recognised by their contents, not by the file name. Data that
//! cannot be read completely is reported as a [`Problem`], never passed over.

use crate::error::Result;
use serde::{Deserialize, Serialize};
use std::io::{Cursor, Read};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Archives inside archives.
    pub depth: usize,
    /// Bytes that one file may expand to in total.
    pub bytes: u64,
    /// Files that one file may contain in total.
    pub files: usize,
    pub time: Duration,
}

/// Memory for one decoder. The strongest usual settings need a quarter of it.
const MEMORY_KIB: u32 = 256 << 10;

/// Why something could not be inspected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Encrypted,
    UnsupportedFormat,
    Damaged,
    TooLarge,
    TooDeep,
    TooManyFiles,
    TooSlow,
    /// A Git LFS file that is not on this computer.
    Missing,
}

impl Reason {
    pub fn text(self) -> &'static str {
        match self {
            Self::Encrypted => "is encrypted",
            Self::UnsupportedFormat => "has a format that gm cannot open",
            Self::Damaged => "is damaged or not what it seems to be",
            Self::TooLarge => "expands to more than security.max_unpacked_bytes",
            Self::TooDeep => "is nested deeper than security.max_archive_depth",
            Self::TooManyFiles => "contains more than security.max_unpacked_files files",
            Self::TooSlow => "takes longer to open than security.max_unpack_secs",
            Self::Missing => "is not on this computer",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub reason: Reason,
    pub format: &'static str,
    /// Place inside the file, empty for the file itself.
    pub member: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Zip,
    Tar,
    Ar,
    Gzip,
    Bzip2,
    Xz,
    Lzip,
    Zstd,
    SevenZip,
    Pdf,
    /// Recognised, but there is nothing here that could read it.
    Closed(Reason, &'static str),
}

/// Beginnings of files that nobody can look into without a key or another program.
const CLOSED: &[(&[u8], Reason, &str)] = &[
    (b"Rar!\x1a\x07", Reason::UnsupportedFormat, "RAR archive"),
    (b"MSCF\0\0\0\0", Reason::UnsupportedFormat, "CAB archive"),
    (b"xar!", Reason::UnsupportedFormat, "xar archive"),
    (b"hsqs", Reason::UnsupportedFormat, "SquashFS image"),
    (b"\xed\xab\xee\xdb", Reason::UnsupportedFormat, "RPM package"),
    (b"\x04\x22\x4d\x18", Reason::UnsupportedFormat, "LZ4 file"),
    (b"\x1f\x9d", Reason::UnsupportedFormat, "compress (.Z) file"),
    (b"\x1f\xa0", Reason::UnsupportedFormat, "compress (.z) file"),
    (b"\xff\x06\0\0sNaPpY", Reason::UnsupportedFormat, "Snappy file"),
    (b"\x89LZO\0\r\n\x1a\n", Reason::UnsupportedFormat, "LZO file"),
    (b"PACK\0\0\0\x02", Reason::UnsupportedFormat, "Git pack"),
    (b"PACK\0\0\0\x03", Reason::UnsupportedFormat, "Git pack"),
    (b"# v2 git bundle\n", Reason::UnsupportedFormat, "Git bundle"),
    (b"# v3 git bundle\n", Reason::UnsupportedFormat, "Git bundle"),
    (b"Salted__", Reason::Encrypted, "OpenSSL file"),
    (b"\0GITCRYPT\0", Reason::Encrypted, "git-crypt file"),
    (b"age-encryption.org/", Reason::Encrypted, "age file"),
    (b"-----BEGIN AGE ENCRYPTED FILE-----", Reason::Encrypted, "age file"),
    (b"-----BEGIN PGP MESSAGE-----", Reason::Encrypted, "OpenPGP message"),
    (b"$ANSIBLE_VAULT;", Reason::Encrypted, "Ansible vault"),
    (b"LUKS\xba\xbe", Reason::Encrypted, "LUKS volume"),
    (
        b"\x03\xd9\xa2\x9a\x67\xfb\x4b\xb5",
        Reason::Encrypted,
        "KeePass database",
    ),
    (b"GPGF", Reason::Encrypted, "GnuPG key box"),
];

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Every format that the data is, because one file can be valid as two of them.
fn detect(c: &[u8]) -> Vec<Format> {
    let mut found = vec![];
    if c.starts_with(b"PK\x03\x04") || zip_end(c) {
        found.push(Format::Zip);
    }
    if is_tar(c) {
        found.push(Format::Tar);
    }
    if find(&c[..c.len().min(1024)], b"%PDF-").is_some() {
        found.push(Format::Pdf);
    }
    let text = c.strip_prefix(b"\xef\xbb\xbf").unwrap_or(c).trim_ascii_start();
    let other = match c {
        [0x1f, 0x8b, 8, ..] => Some(Format::Gzip),
        [b'B', b'Z', b'h', b'1'..=b'9', rest @ ..]
            if rest.starts_with(b"\x31\x41\x59\x26\x53\x59") || rest.starts_with(b"\x17\x72\x45\x38\x50\x90") =>
        {
            Some(Format::Bzip2)
        }
        _ if c.starts_with(b"\xfd7zXZ\0") => Some(Format::Xz),
        _ if c.starts_with(b"LZIP\x01") => Some(Format::Lzip),
        _ if c.starts_with(b"\x28\xb5\x2f\xfd") || skippable(c).is_some() => Some(Format::Zstd),
        _ if c.starts_with(b"7z\xbc\xaf\x27\x1c") => Some(Format::SevenZip),
        _ if c.starts_with(b"!<arch>\n") => Some(Format::Ar),
        // An encrypted Office document is an OLE file with a stream of this name.
        _ if c.starts_with(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1")
            && find(c, &"EncryptedPackage".bytes().flat_map(|b| [b, 0]).collect::<Vec<u8>>()).is_some() =>
        {
            Some(Format::Closed(Reason::Encrypted, "Office document"))
        }
        _ => CLOSED
            .iter()
            .find(|(magic, _, _)| c.starts_with(magic) || text.starts_with(magic))
            .map(|(_, reason, name)| Format::Closed(*reason, name)),
    };
    found.extend(other);
    found
}

/// The record at the end of a ZIP file. Programs and installers can have one after other data.
fn zip_end(c: &[u8]) -> bool {
    let tail = &c[c.len().saturating_sub(22 + 0xffff)..];
    tail.windows(22)
        .enumerate()
        .rev()
        .filter(|(_, w)| w.starts_with(b"PK\x05\x06"))
        .any(|(i, w)| i + 22 + usize::from(u16::from_le_bytes([w[20], w[21]])) == tail.len())
}

/// Checks the header's checksum, because old archives have no other mark.
fn is_tar(c: &[u8]) -> bool {
    let Some(h) = c.get(..512) else { return false };
    let Ok(stated) = std::str::from_utf8(&h[148..156]) else {
        return false;
    };
    let Ok(stated) = u32::from_str_radix(stated.trim_matches(['\0', ' ']), 8) else {
        return false;
    };
    let sum: u32 = h
        .iter()
        .enumerate()
        .map(|(i, b)| u32::from(if (148..156).contains(&i) { b' ' } else { *b }))
        .sum();
    stated == sum && h[0] != 0
}

/// Length of a Zstandard frame that decoders pass over.
fn skippable(c: &[u8]) -> Option<usize> {
    match c {
        [0x50..=0x5f, 0x2a, 0x4d, 0x18, a, b, d, e, ..] => Some(8 + u32::from_le_bytes([*a, *b, *d, *e]) as usize),
        _ => None,
    }
}

/// Data that looks compressed or encrypted although its format is not known. This is a guess,
/// so callers should warn and not refuse.
pub fn looks_opaque(c: &[u8]) -> bool {
    const MEDIA: &[&[u8]] = &[
        b"\x89PNG",
        b"\xff\xd8\xff",
        b"GIF8",
        b"RIFF",
        b"OggS",
        b"ID3",
        b"fLaC",
        b"\x1a\x45\xdf\xa3",
        b"wOFF",
        b"wOF2",
        b"8BPS",
        b"\xff\xfb",
        b"FLV\x01",
        b"\0\0\x01\xba",
        b"\x7fELF",
        b"MZ",
    ];
    if c.len() < 4096 || MEDIA.iter().any(|m| c.starts_with(m)) || c[4..].starts_with(b"ftyp") || !detect(c).is_empty()
    {
        return false;
    }
    let sample = &c[..c.len().min(64 << 10)];
    let mut counts = [0u32; 256];
    sample.iter().for_each(|b| counts[*b as usize] += 1);
    let n = sample.len() as f64;
    let entropy: f64 = counts
        .iter()
        .filter(|c| **c > 0)
        .map(|c| f64::from(*c) / n)
        .map(|p| -p * p.log2())
        .sum();
    entropy > 7.9
}

/// Receives a label and the bytes behind it.
pub type Each<'a> = dyn FnMut(&str, &[u8]) -> Result<()> + 'a;

struct Unpacker<'a, 'b> {
    limits: Limits,
    start: Instant,
    bytes: u64,
    files: usize,
    each: &'a mut Each<'b>,
    problems: Vec<Problem>,
}

/// Hands every readable part of `content` to `each`, first of all what is not compressed, and
/// returns what could not be read.
pub fn unpack(content: &[u8], limits: Limits, each: &mut Each) -> Result<Vec<Problem>> {
    let mut u = Unpacker {
        limits,
        start: Instant::now(),
        bytes: 0,
        files: 0,
        each,
        problems: vec![],
    };
    u.open("", content, 0)?;
    Ok(u.problems)
}

type Part<T = ()> = std::result::Result<T, Reason>;

fn join(member: &str, name: &str) -> String {
    format!("{member}!{name}")
}

/// Everything outside of `ranges`, one piece per line.
fn gaps(content: &[u8], mut ranges: Vec<(usize, usize)>) -> Vec<u8> {
    ranges.sort_unstable();
    let mut out = vec![];
    let mut at = 0;
    for (start, end) in ranges {
        if start > at {
            out.extend_from_slice(&content[at..start.min(content.len())]);
            out.push(b'\n');
        }
        at = at.max(end).min(content.len());
    }
    out.extend_from_slice(&content[at..]);
    out
}

impl Unpacker<'_, '_> {
    fn problem(&mut self, reason: Reason, format: &'static str, member: &str) {
        self.problems.push(Problem {
            reason,
            format,
            member: member.into(),
        });
    }

    fn late(&self) -> bool {
        self.start.elapsed() > self.limits.time
    }

    /// Reads to the end, but never more than the limits allow.
    fn read(&mut self, mut from: impl Read) -> Part<Vec<u8>> {
        let mut out = vec![];
        let mut buf = [0u8; 64 << 10];
        loop {
            if self.late() {
                return Err(Reason::TooSlow);
            }
            let n = match from.read(&mut buf) {
                Ok(0) => return Ok(out),
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return Err(Reason::Damaged),
            };
            self.bytes += n as u64;
            if self.bytes > self.limits.bytes {
                return Err(Reason::TooLarge);
            }
            out.extend_from_slice(&buf[..n]);
        }
    }

    /// Hands over one part and looks into it when it is itself compressed.
    fn open(&mut self, member: &str, content: &[u8], depth: usize) -> Result<()> {
        self.files += 1;
        if self.files > self.limits.files + 1 {
            return Ok(());
        }
        let formats = detect(content);
        let mut covered = false;
        for f in formats {
            let name = match f {
                Format::Zip => "ZIP archive",
                Format::Tar => "tar archive",
                Format::Ar => "ar archive",
                Format::Gzip => "gzip file",
                Format::Bzip2 => "bzip2 file",
                Format::Xz => "xz file",
                Format::Lzip => "lzip file",
                Format::Zstd => "Zstandard file",
                Format::SevenZip => "7z archive",
                Format::Pdf => "PDF document",
                Format::Closed(reason, name) => {
                    self.problem(reason, name, member);
                    continue;
                }
            };
            if depth >= self.limits.depth {
                self.problem(Reason::TooDeep, name, member);
                continue;
            }
            let result = match f {
                Format::Zip => self.zip(member, content, depth)?,
                Format::Tar => self.tar(member, content, depth)?,
                Format::Ar => self.ar(member, content, depth)?,
                Format::SevenZip => self.seven(member, content, depth)?,
                Format::Pdf => self.pdf(member, content, depth)?,
                _ => self.stream(f, member, content, depth)?,
            };
            match result {
                Ok(()) => covered |= f != Format::Pdf,
                Err(reason) => self.problem(reason, name, member),
            }
        }
        // What an archive says about itself was handed over by its own function.
        if covered { Ok(()) } else { (self.each)(member, content) }
    }

    fn room(&self) -> Part {
        if self.files >= self.limits.files {
            Err(Reason::TooManyFiles)
        } else if self.late() {
            Err(Reason::TooSlow)
        } else {
            Ok(())
        }
    }

    /// Gzip, bzip2, xz, lzip and Zstandard: one file, perhaps in several pieces.
    fn stream(&mut self, f: Format, member: &str, content: &[u8], depth: usize) -> Result<Part> {
        let mut rest = content;
        let mut out = vec![];
        let mut about = vec![];
        while !rest.is_empty() {
            let part = match f {
                Format::Gzip if rest.starts_with(&[0x1f, 0x8b]) => {
                    let mut d = flate2::bufread::GzDecoder::new(rest);
                    let part = self.read(&mut d);
                    if let Some(h) = d.header() {
                        for field in [h.filename(), h.comment(), h.extra()].into_iter().flatten() {
                            about.extend_from_slice(field);
                            about.push(b'\n');
                        }
                    }
                    rest = d.into_inner();
                    part
                }
                Format::Bzip2 if rest.starts_with(b"BZh") => {
                    let mut d = bzip2::bufread::BzDecoder::new(rest);
                    let part = self.read(&mut d);
                    rest = d.into_inner();
                    part
                }
                Format::Xz if rest.starts_with(b"\xfd7zXZ\0") => {
                    self.read(lzma_rust2::XzReader::new_mem_limit(&mut rest, false, MEMORY_KIB))
                }
                Format::Lzip if rest.starts_with(b"LZIP") => {
                    // Reads all pieces.
                    let part = self.read(lzma_rust2::LzipReader::new(&mut rest));
                    rest = &[];
                    part
                }
                Format::Zstd => match skippable(rest) {
                    Some(n) => {
                        let n = n.min(rest.len());
                        about.extend_from_slice(&rest[..n]);
                        about.push(b'\n');
                        rest = &rest[n..];
                        continue;
                    }
                    None if rest.starts_with(b"\x28\xb5\x2f\xfd") => {
                        match ruzstd::decoding::StreamingDecoder::new_with_max_window_size(
                            &mut rest,
                            u64::from(MEMORY_KIB) << 10,
                        ) {
                            Ok(d) => self.read(d),
                            Err(_) => Err(Reason::Damaged),
                        }
                    }
                    None => break,
                },
                _ => break,
            };
            match part {
                Ok(p) => out.extend_from_slice(&p),
                Err(e) => return Ok(Err(e)),
            }
        }
        if !about.is_empty() {
            (self.each)(&join(member, "(header)"), &about)?;
        }
        // Zero bytes only fill up a block.
        if rest.iter().any(|b| *b != 0) {
            self.open(&join(member, "(data after the end)"), rest, depth + 1)?;
        }
        self.open(member, &out, depth + 1)?;
        Ok(Ok(()))
    }

    fn zip(&mut self, member: &str, content: &[u8], depth: usize) -> Result<Part> {
        let Ok(mut archive) = zip::ZipArchive::new(Cursor::new(content)) else {
            return Ok(Err(Reason::Damaged));
        };
        let mut ranges = vec![];
        let mut starts = std::collections::BTreeSet::new();
        for i in 0..archive.len() {
            if let Err(e) = self.room() {
                return Ok(Err(e));
            }
            let (name, encrypted, directory) = {
                let Ok(f) = archive.by_index_raw(i) else {
                    return Ok(Err(Reason::Damaged));
                };
                let Some(start) = f.data_start() else {
                    return Ok(Err(Reason::Damaged));
                };
                let at = |n: u64| usize::try_from(n).unwrap_or(usize::MAX);
                ranges.push((at(start), at(start.saturating_add(f.compressed_size()))));
                starts.insert(f.header_start());
                (
                    String::from_utf8_lossy(f.name_raw()).into_owned(),
                    f.encrypted(),
                    f.is_dir() && f.size() == 0,
                )
            };
            let label = join(member, &name);
            if directory {
                continue;
            }
            if encrypted {
                self.problem(Reason::Encrypted, "ZIP archive", &label);
                continue;
            }
            let part = match archive.by_index(i) {
                Ok(f) => self.read(f),
                Err(zip::result::ZipError::CompressionMethodNotSupported(_))
                | Err(zip::result::ZipError::UnsupportedArchive(_)) => Err(Reason::UnsupportedFormat),
                Err(_) => Err(Reason::Damaged),
            };
            match part {
                Ok(data) => self.open(&label, &data, depth + 1)?,
                Err(e @ (Reason::TooLarge | Reason::TooSlow)) => return Ok(Err(e)),
                Err(e) => self.problem(e, "ZIP archive", &label),
            }
        }
        // Names, comments and whatever stands between the files.
        let about = gaps(content, ranges);
        (self.each)(&join(member, "(names and comments)"), &about)?;
        let listed = starts.len();
        if about.windows(4).filter(|w| *w == b"PK\x03\x04").count() > listed {
            // Files that the index does not name. Common programs do not show them either.
            return Ok(Err(Reason::Damaged));
        }
        Ok(Ok(()))
    }

    fn tar(&mut self, member: &str, content: &[u8], depth: usize) -> Result<Part> {
        let mut archive = tar::Archive::new(content);
        // Archives that were written one after the other.
        archive.set_ignore_zeros(true);
        let Ok(entries) = archive.entries() else {
            return Ok(Err(Reason::Damaged));
        };
        let mut ranges = vec![];
        // Raw: headers with long names and attributes are entries like any other.
        for entry in entries.raw(true) {
            if let Err(e) = self.room() {
                return Ok(Err(e));
            }
            let Ok(entry) = entry else {
                return Ok(Err(Reason::Damaged));
            };
            let start = usize::try_from(entry.raw_file_position()).unwrap_or(usize::MAX);
            let size = usize::try_from(entry.size()).unwrap_or(usize::MAX);
            if size == 0 {
                continue;
            }
            let Some(data) = start.checked_add(size).and_then(|end| content.get(start..end)) else {
                return Ok(Err(Reason::Damaged));
            };
            ranges.push((start, start + size));
            let label = join(member, &String::from_utf8_lossy(&entry.path_bytes()));
            self.open(&label, data, depth + 1)?;
        }
        (self.each)(&join(member, "(names)"), &gaps(content, ranges))?;
        Ok(Ok(()))
    }

    /// Debian packages and static libraries.
    fn ar(&mut self, member: &str, content: &[u8], depth: usize) -> Result<Part> {
        let mut at = 8;
        let mut names = vec![];
        while at < content.len() {
            if let Err(e) = self.room() {
                return Ok(Err(e));
            }
            let Some(header) = content.get(at..at + 60).filter(|h| h.ends_with(b"`\n")) else {
                return Ok(Err(Reason::Damaged));
            };
            names.extend_from_slice(header);
            let size = String::from_utf8_lossy(&header[48..58]).trim().parse::<usize>();
            let start = at + 60;
            let Some(end) = size
                .ok()
                .and_then(|s| start.checked_add(s))
                .filter(|e| *e <= content.len())
            else {
                return Ok(Err(Reason::Damaged));
            };
            let name = String::from_utf8_lossy(&header[..16]);
            self.open(&join(member, name.trim_end()), &content[start..end], depth + 1)?;
            at = end + end % 2;
        }
        (self.each)(&join(member, "(names)"), &names)?;
        Ok(Ok(()))
    }

    fn seven(&mut self, member: &str, content: &[u8], depth: usize) -> Result<Part> {
        use sevenz_rust2::{ArchiveReader, Error, Password};
        let reason = |e: &Error| match e {
            Error::PasswordRequired | Error::MaybeBadPassword(_) => Reason::Encrypted,
            Error::UnsupportedCompressionMethod(m) if m.to_ascii_uppercase().contains("AES") => Reason::Encrypted,
            Error::UnsupportedCompressionMethod(_)
            | Error::Unsupported(_)
            | Error::ExternalUnsupported
            | Error::UnsupportedVersion { .. } => Reason::UnsupportedFormat,
            Error::MaxMemLimited { .. } | Error::TotalSizeLimitExceeded { .. } => Reason::TooLarge,
            Error::EntryLimitExceeded { .. } => Reason::TooManyFiles,
            _ => Reason::Damaged,
        };
        let mut reader =
            match ArchiveReader::new_with_memory_limit(Cursor::new(content), Password::empty(), MEMORY_KIB as usize) {
                Ok(r) => r,
                Err(e) => return Ok(Err(reason(&e))),
            };
        reader.set_thread_count(1);
        let mut names = vec![];
        let mut stopped: Result<Part> = Ok(Ok(()));
        let walked = reader.for_each_entries(|entry, data| {
            names.extend_from_slice(entry.name().as_bytes());
            names.push(b'\n');
            if entry.is_directory() {
                return Ok(true);
            }
            stopped = match self.room().and_then(|()| self.read(data)) {
                Ok(data) => self.open(&join(member, entry.name()), &data, depth + 1).map(Ok),
                Err(e) => Ok(Err(e)),
            };
            Ok(matches!(stopped, Ok(Ok(()))))
        });
        if let Err(e) = stopped? {
            return Ok(Err(e));
        }
        if let Err(e) = walked {
            return Ok(Err(reason(&e)));
        }
        (self.each)(&join(member, "(names)"), &names)?;
        // Start header: the position and size of the index, which is the last part.
        let number = |at: usize| {
            content
                .get(at..at + 8)
                .and_then(|b| <[u8; 8]>::try_from(b).ok())
                .map_or(0, u64::from_le_bytes)
        };
        let end = number(12).saturating_add(number(20)).saturating_add(32);
        let rest = usize::try_from(end).ok().and_then(|e| content.get(e..)).unwrap_or(&[]);
        if !rest.is_empty() {
            self.open(&join(member, "(data after the end)"), rest, depth + 1)?;
        }
        Ok(Ok(()))
    }

    /// Compressed streams of a PDF document. The rest of it is text and is scanned as it is.
    fn pdf(&mut self, member: &str, content: &[u8], depth: usize) -> Result<Part> {
        if find(content, b"/Encrypt ").is_some() || find(content, b"/Encrypt\n").is_some() {
            return Ok(Err(Reason::Encrypted));
        }
        let mut text = vec![];
        let mut at = 0;
        let mut number = 0;
        let mut closed = None;
        while let Some(p) = find(&content[at..], b"stream") {
            let word = at + p;
            at = word + 6;
            let start = match &content[at..] {
                [b'\r', b'\n', ..] => at + 2,
                [b'\n', ..] => at + 1,
                _ => continue,
            };
            let head = &content[word.saturating_sub(4096)..word];
            let head = &head[head.windows(3).rposition(|w| w == b"obj").unwrap_or(0)..];
            if !head.trim_ascii_end().ends_with(b">>") {
                continue;
            }
            if let Err(e) = self.room() {
                return Ok(Err(e));
            }
            number += 1;
            let end = find(&content[start..], b"endstream").map_or(content.len(), |e| start + e);
            let data = &content[start..end];
            at = end;
            let has = |f: &[u8]| find(head, f).is_some();
            if [
                b"/LZWDecode".as_slice(),
                b"/ASCII85Decode",
                b"/ASCIIHexDecode",
                b"/BrotliDecode",
                b"/Crypt",
            ]
            .iter()
            .any(|f| has(f))
            {
                closed = Some(Reason::UnsupportedFormat);
                continue;
            }
            if !has(b"/FlateDecode") && !has(b"/Fl ") {
                continue;
            }
            // Many programs write a wrong checksum at the end, so everything before it counts.
            let mut decoder = flate2::bufread::ZlibDecoder::new(data);
            let mut plain = vec![];
            let mut buf = [0u8; 64 << 10];
            while let Ok(n @ 1..) = decoder.read(&mut buf) {
                self.bytes += n as u64;
                if self.bytes > self.limits.bytes {
                    return Ok(Err(Reason::TooLarge));
                }
                if self.late() {
                    return Ok(Err(Reason::TooSlow));
                }
                plain.extend_from_slice(&buf[..n]);
            }
            if plain.is_empty() && data.len() > 16 {
                closed = Some(Reason::Damaged);
            } else if detect(&plain).is_empty() {
                text.extend_from_slice(&plain);
                text.push(b'\n');
            } else {
                self.open(&join(member, &format!("(stream {number})")), &plain, depth + 1)?;
            }
        }
        if !text.is_empty() {
            (self.each)(&join(member, "(text)"), &text)?;
        }
        Ok(closed.map_or(Ok(()), Err))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const LIMITS: Limits = Limits {
        depth: 4,
        bytes: 1 << 20,
        files: 100,
        time: Duration::from_secs(20),
    };

    fn run(content: &[u8], limits: Limits) -> (Vec<(String, Vec<u8>)>, Vec<Problem>) {
        let mut parts = vec![];
        let problems = unpack(content, limits, &mut |m, c| {
            parts.push((m.to_owned(), c.to_vec()));
            Ok(())
        })
        .unwrap();
        (parts, problems)
    }
    fn contains(parts: &[(String, Vec<u8>)], member: &str, text: &str) -> bool {
        parts
            .iter()
            .any(|(m, c)| m == member && find(c, text.as_bytes()).is_some())
    }
    fn gz(data: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::GzEncoder::new(vec![], flate2::Compression::default());
        e.write_all(data).unwrap();
        e.finish().unwrap()
    }
    fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut z = zip::ZipWriter::new(Cursor::new(vec![]));
        for (n, c) in files {
            z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(c).unwrap();
        }
        z.finish().unwrap().into_inner()
    }
    fn tar(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut b = tar::Builder::new(vec![]);
        for (n, c) in files {
            let mut h = tar::Header::new_gnu();
            h.as_old_mut().name[..n.len()].copy_from_slice(n.as_bytes());
            h.set_size(c.len() as u64);
            h.set_cksum();
            b.append(&h, *c).unwrap();
        }
        b.into_inner().unwrap()
    }

    #[test]
    fn nested_archives_are_opened_whatever_their_name() {
        let inner = zip(&[("deep/notes.txt", b"needle in a haystack")]);
        let data = gz(&tar(&[("a.dat", &inner), ("b.txt", b"plain text")]));
        let (parts, problems) = run(&data, LIMITS);
        assert_eq!(problems, []);
        assert!(contains(&parts, "!a.dat!deep/notes.txt", "needle"), "{parts:?}");
        assert!(contains(&parts, "!b.txt", "plain text"));
        assert!(contains(&parts, "!(names)", "b.txt"));
    }

    #[test]
    fn every_stream_format_is_read() {
        let text = b"needle needle needle needle needle needle";
        let mut b = bzip2::write::BzEncoder::new(vec![], bzip2::Compression::best());
        b.write_all(text).unwrap();
        let mut x = lzma_rust2::XzWriter::new(vec![], lzma_rust2::XzOptions::with_preset(1)).unwrap();
        x.write_all(text).unwrap();
        let z = ruzstd::encoding::compress_to_vec(text.as_slice(), ruzstd::encoding::CompressionLevel::Fastest);
        for data in [gz(text), b.finish().unwrap(), x.finish().unwrap(), z] {
            // Two in a row are one file, and what follows is not ignored.
            let twice = [data.clone(), data.clone(), b"hidden tail".to_vec()].concat();
            let (parts, problems) = run(&twice, LIMITS);
            assert_eq!(problems, [], "{:?}", &data[..4]);
            assert!(parts.iter().any(|(m, c)| m.is_empty() && c.len() == 2 * text.len()));
            assert!(contains(&parts, "!(data after the end)", "hidden tail"));
        }
    }

    #[test]
    fn hostile_names_and_links_are_only_labels() {
        let mut b = tar::Builder::new(vec![]);
        let mut h = tar::Header::new_gnu();
        h.as_old_mut().name[..13].copy_from_slice(b"../../etc/x\0\0");
        h.set_size(6);
        h.set_cksum();
        b.append(&h, b"needle".as_slice()).unwrap();
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(tar::EntryType::Symlink);
        h.as_old_mut().name[..4].copy_from_slice(b"link");
        h.set_link_name_literal("/etc/passwd").unwrap();
        h.set_size(0);
        h.set_cksum();
        b.append(&h, std::io::empty()).unwrap();
        let (parts, problems) = run(&b.into_inner().unwrap(), LIMITS);
        assert_eq!(problems, []);
        assert!(contains(&parts, "!../../etc/x", "needle"));
        assert!(contains(&parts, "!(names)", "/etc/passwd"));
    }

    #[test]
    fn bombs_stop_at_the_limits() {
        let reason = |data: &[u8], limits| run(data, limits).1.first().map(|p| p.reason);
        let zeros = vec![0u8; 4 << 20];
        assert_eq!(reason(&gz(&zeros), LIMITS), Some(Reason::TooLarge));
        assert_eq!(reason(&zip(&[("a", &zeros)]), LIMITS), Some(Reason::TooLarge));
        // The total counts, not each file.
        let half = vec![1u8; 600 << 10];
        assert_eq!(
            reason(&zip(&[("a", &half), ("b", &half)]), LIMITS),
            Some(Reason::TooLarge)
        );
        let names: Vec<String> = (0..200).map(|i| format!("f{i}")).collect();
        let many: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), b"x".as_slice())).collect();
        assert_eq!(reason(&zip(&many), LIMITS), Some(Reason::TooManyFiles));
        assert_eq!(reason(&tar(&many), LIMITS), Some(Reason::TooManyFiles));
        let mut deep = b"text".to_vec();
        for _ in 0..6 {
            deep = gz(&deep);
        }
        assert_eq!(reason(&deep, LIMITS), Some(Reason::TooDeep));
        let slow = Limits {
            time: Duration::ZERO,
            ..LIMITS
        };
        assert_eq!(reason(&gz(b"x"), slow), Some(Reason::TooSlow));
    }

    #[test]
    fn what_cannot_be_read_is_reported() {
        let reason = |data: &[u8]| run(data, LIMITS).1.first().map(|p| p.reason);
        let mut broken = gz(&[7u8; 5000]);
        broken.truncate(20);
        assert_eq!(reason(&broken), Some(Reason::Damaged));
        assert_eq!(reason(b"PK\x03\x04rest"), Some(Reason::Damaged));
        assert_eq!(reason(b"Rar!\x1a\x07\x01\0"), Some(Reason::UnsupportedFormat));
        assert_eq!(reason(b"age-encryption.org/v1\n-> X25519 "), Some(Reason::Encrypted));
        assert_eq!(reason(b"\n  -----BEGIN PGP MESSAGE-----\n"), Some(Reason::Encrypted));
        assert_eq!(
            reason(b"%PDF-1.7\ntrailer << /Encrypt 5 0 R >>"),
            Some(Reason::Encrypted)
        );
        // Also deep inside another file.
        let (_, problems) = run(&gz(&tar(&[("x.age", b"age-encryption.org/v1\n")])), LIMITS);
        assert_eq!(problems[0].member, "!x.age");
        // Text about these formats is not one of them.
        assert_eq!(reason(b"The header is `age-encryption.org/v1`."), None);
    }

    #[test]
    fn a_zip_file_cannot_hide_a_member() {
        let whole = zip(&[("shown.txt", b"nothing"), ("hidden.txt", b"needle")]);
        // Remove the second file from the index at the end, but not from the archive.
        let central = whole.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        let second = central
            + 4
            + whole[central + 4..]
                .windows(4)
                .position(|w| w == b"PK\x01\x02")
                .unwrap();
        let end = whole.windows(4).position(|w| w == b"PK\x05\x06").unwrap();
        let mut cut = [&whole[..second], &whole[end..]].concat();
        let record = cut.len() - 22;
        cut[record + 8] = 1;
        cut[record + 10] = 1;
        let size = u32::try_from(second - central).unwrap().to_le_bytes();
        cut[record + 12..record + 16].copy_from_slice(&size);
        let (_, problems) = run(&cut, LIMITS);
        assert_eq!(problems.first().map(|p| p.reason), Some(Reason::Damaged));
        // A program in front of the archive does not hide it.
        let (parts, problems) = run(&[b"MZ program ".as_slice(), &whole].concat(), LIMITS);
        assert_eq!(problems, []);
        assert!(contains(&parts, "!hidden.txt", "needle"));
    }

    #[test]
    fn seven_zip_archives_are_read() {
        let mut w = sevenz_rust2::ArchiveWriter::new(Cursor::new(vec![])).unwrap();
        w.push_archive_entry(
            sevenz_rust2::ArchiveEntry::new_file("a.txt"),
            Some(b"needle".as_slice()),
        )
        .unwrap();
        let data = w.finish().unwrap().into_inner();
        let (parts, problems) = run(&[data, b"tail".to_vec()].concat(), LIMITS);
        assert_eq!(problems, []);
        assert!(contains(&parts, "!a.txt", "needle"), "{parts:?}");
        assert!(contains(&parts, "!(data after the end)", "tail"));
    }

    #[test]
    fn compressed_streams_of_a_pdf_are_read() {
        let mut e = flate2::write::ZlibEncoder::new(vec![], flate2::Compression::default());
        e.write_all(b"BT (needle) Tj ET").unwrap();
        let body = e.finish().unwrap();
        let pdf = [
            b"%PDF-1.7\n1 0 obj\n<< /Filter /FlateDecode /Length 9 >>\nstream\n".as_slice(),
            &body,
            b"\nendstream\nendobj\n",
        ]
        .concat();
        let (parts, problems) = run(&pdf, LIMITS);
        assert_eq!(problems, []);
        assert!(contains(&parts, "!(text)", "needle"));
        assert!(contains(&parts, "", "/FlateDecode"));
    }

    #[test]
    fn only_unknown_dense_data_looks_opaque() {
        let mut noise = vec![0u8; 8192];
        getrandom::fill(&mut noise).unwrap();
        noise[0] = b'Q';
        assert!(looks_opaque(&noise));
        noise[..4].copy_from_slice(b"\x89PNG");
        assert!(!looks_opaque(&noise));
        assert!(!looks_opaque(&b"plain text ".repeat(2000)));
    }
}
