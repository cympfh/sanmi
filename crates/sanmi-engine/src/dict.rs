//! The compact binary dictionary (`sanmi.dict`).
//!
//! Built from the Mozc OSS dictionary by `sanmi-dictgen` and memory-mapped
//! at run time, so every process that loads the IME shares the same pages.
//!
//! Layout (little endian):
//! ```text
//! magic "SANMIDIC" | version u32 | n u32 | unknown_id u16 | reserved u16
//! matrix_off u64 | matrix_len u64 | fst_off u64 | fst_len u64 | entries_off u64 | entries_len u64
//! (version 2) flags_off u64 | flags_len u64
//! matrix: n*n i16, index = prev_right_id * n + next_left_id
//! flags:  n bytes, one per POS id ([`FLAG_ATTACH`]: attaches to the previous phrase)
//! fst:    reading (UTF-8 hiragana) -> byte offset of its group in entries
//! entries: per reading: count u16, then count x (lid u16, rid u16, cost i16, len u8, surface)
//! ```

use std::fmt;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

const MAGIC: &[u8; 8] = b"SANMIDIC";
const VERSION: u32 = 2;
const HEADER_LEN_V1: usize = 8 + 4 + 4 + 2 + 2 + 8 * 6;
const HEADER_LEN: usize = HEADER_LEN_V1 + 8 * 2;

/// POS flag: words with this id (particles, auxiliaries, suffixes) attach to
/// the previous phrase (文節) instead of starting a new one.
pub const FLAG_ATTACH: u8 = 1;
/// POS flag: words with this id only make sense after another word
/// (auxiliaries, dependent verbs and nouns such as み of みる or みたい), so
/// they are not a good way to begin the input.
pub const FLAG_DEPENDENT: u8 = 2;

/// One dictionary entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub lid: u16,
    pub rid: u16,
    pub cost: i16,
    pub surface: String,
}

#[derive(Debug)]
pub struct DictError(pub String);

impl fmt::Display for DictError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "dictionary: {}", self.0)
    }
}

impl std::error::Error for DictError {}

pub(crate) enum Backing {
    Mmap(memmap2::Mmap),
    Owned(Vec<u8>),
}

impl AsRef<[u8]> for Backing {
    fn as_ref(&self) -> &[u8] {
        match self {
            Backing::Mmap(m) => m,
            Backing::Owned(v) => v,
        }
    }
}

/// A sub-slice of the shared backing bytes (for `fst`).
#[derive(Clone)]
pub struct Slice {
    pub(crate) data: Arc<Backing>,
    pub(crate) range: Range<usize>,
}

impl AsRef<[u8]> for Slice {
    fn as_ref(&self) -> &[u8] {
        &self.data.as_ref().as_ref()[self.range.clone()]
    }
}

/// A loaded dictionary.
pub struct Dictionary {
    data: Arc<Backing>,
    n: usize,
    unknown_id: u16,
    matrix: Range<usize>,
    fst: fst::raw::Fst<Slice>,
    entries: Range<usize>,
    /// Empty for version-1 files.
    flags: Range<usize>,
}

impl fmt::Debug for Dictionary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Dictionary")
            .field("ids", &self.n)
            .field("readings", &self.fst.len())
            .finish()
    }
}

pub(crate) fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}
pub(crate) fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}
pub(crate) fn u64_at(b: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(b[i..i + 8].try_into().unwrap())
}

impl Dictionary {
    /// Memory-maps a dictionary file.
    pub fn open(path: &Path) -> Result<Self, DictError> {
        let file =
            std::fs::File::open(path).map_err(|e| DictError(format!("{}: {e}", path.display())))?;
        // SAFETY: the file is opened read-only and is not modified while
        // mapped (the installer replaces it only by renaming).
        let mmap = unsafe { memmap2::Mmap::map(&file) }
            .map_err(|e| DictError(format!("{}: {e}", path.display())))?;
        Self::from_backing(Backing::Mmap(mmap))
    }

    /// Loads a dictionary from bytes (tests, small fixtures).
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, DictError> {
        Self::from_backing(Backing::Owned(bytes))
    }

    fn from_backing(backing: Backing) -> Result<Self, DictError> {
        let b = backing.as_ref();
        if b.len() < HEADER_LEN_V1 || &b[..8] != MAGIC {
            return Err(DictError("not a sanmi dictionary".into()));
        }
        let version = u32_at(b, 8);
        if version != 1 && version != VERSION {
            return Err(DictError(format!("unsupported version {version}")));
        }
        if version == 2 && b.len() < HEADER_LEN {
            return Err(DictError("truncated header".into()));
        }
        let n = u32_at(b, 12) as usize;
        let unknown_id = u16_at(b, 16);
        let sec = |k: usize| -> Result<Range<usize>, DictError> {
            let off = u64_at(b, 20 + k * 16) as usize;
            let len = u64_at(b, 28 + k * 16) as usize;
            if off.checked_add(len).is_none_or(|end| end > b.len()) {
                return Err(DictError("truncated file".into()));
            }
            Ok(off..off + len)
        };
        let matrix = sec(0)?;
        let fst_range = sec(1)?;
        let entries = sec(2)?;
        let flags = if version >= 2 { sec(3)? } else { 0..0 };
        if !flags.is_empty() && flags.len() != n {
            return Err(DictError("bad flags size".into()));
        }
        let expected = n
            .checked_mul(n)
            .and_then(|nn| nn.checked_mul(2))
            .ok_or_else(|| DictError("matrix size overflow".into()))?;
        if matrix.len() != expected {
            return Err(DictError("bad matrix size".into()));
        }
        let data = Arc::new(backing);
        let fst = fst::raw::Fst::new(Slice {
            data: data.clone(),
            range: fst_range,
        })
        .map_err(|e| DictError(e.to_string()))?;
        Ok(Dictionary {
            data,
            n,
            unknown_id,
            matrix,
            fst,
            entries,
            flags,
        })
    }

    /// POS flags of a left/right id (0 if unknown or a version-1 file).
    pub fn flags(&self, id: u16) -> u8 {
        if (id as usize) < self.flags.len() {
            self.bytes()[self.flags.start + id as usize]
        } else {
            0
        }
    }

    /// True if this file carries POS flags (version 2+).
    pub fn has_flags(&self) -> bool {
        !self.flags.is_empty()
    }

    fn bytes(&self) -> &[u8] {
        self.data.as_ref().as_ref()
    }

    /// Number of POS ids (the connection matrix is ids x ids).
    pub fn ids(&self) -> usize {
        self.n
    }

    /// POS id used for unknown words.
    pub fn unknown_id(&self) -> u16 {
        self.unknown_id
    }

    /// Connection cost between a word with right id `rid` and the next word
    /// with left id `lid`. Id 0 is BOS/EOS.
    pub fn conn(&self, rid: u16, lid: u16) -> i32 {
        let (r, l) = (rid as usize, lid as usize);
        if r >= self.n || l >= self.n {
            return 10_000;
        }
        let i = self.matrix.start + (r * self.n + l) * 2;
        let b = self.bytes();
        i16::from_le_bytes([b[i], b[i + 1]]) as i32
    }

    pub fn fst(&self) -> &fst::raw::Fst<Slice> {
        &self.fst
    }

    /// Entries of the group at `offset` (an fst output).
    pub fn entries_at(&self, offset: u64) -> Vec<Entry> {
        decode_group(&self.bytes()[self.entries.clone()], offset)
    }

    /// Exact lookup of a reading.
    pub fn lookup(&self, reading: &str) -> Vec<Entry> {
        match self.fst.get(reading.as_bytes()) {
            Some(out) => self.entries_at(out.value()),
            None => Vec::new(),
        }
    }
}

/// Builds a dictionary file.
pub struct Builder {
    n: usize,
    unknown_id: u16,
    matrix: Vec<i16>,
    flags: Vec<u8>,
    entries: Vec<(String, Entry)>,
}

impl Builder {
    /// `matrix` is n*n costs, index = prev_right_id * n + next_left_id.
    pub fn new(n: usize, matrix: Vec<i16>, unknown_id: u16) -> Self {
        assert_eq!(matrix.len(), n * n, "matrix must be n*n");
        Builder {
            n,
            unknown_id,
            matrix,
            flags: vec![0; n],
            entries: Vec::new(),
        }
    }

    /// Sets POS flags for `id` (see [`FLAG_ATTACH`]).
    pub fn set_flags(&mut self, id: u16, flags: u8) {
        if let Some(f) = self.flags.get_mut(id as usize) {
            *f = flags;
        }
    }

    pub fn add(&mut self, reading: &str, lid: u16, rid: u16, cost: i16, surface: &str) {
        if reading.is_empty() || surface.is_empty() || surface.len() > 255 {
            return;
        }
        self.entries.push((
            reading.to_string(),
            Entry {
                lid,
                rid,
                cost,
                surface: surface.to_string(),
            },
        ));
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn build(self) -> Result<Vec<u8>, DictError> {
        let (fst_bytes, blob) = encode_lexicon(self.entries)?;

        let mut out =
            Vec::with_capacity(HEADER_LEN + self.matrix.len() * 2 + fst_bytes.len() + blob.len());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&(self.n as u32).to_le_bytes());
        out.extend_from_slice(&self.unknown_id.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        let matrix_off = HEADER_LEN as u64;
        let matrix_len = (self.matrix.len() * 2) as u64;
        let fst_off = matrix_off + matrix_len;
        let fst_len = fst_bytes.len() as u64;
        let entries_off = fst_off + fst_len;
        let entries_len = blob.len() as u64;
        let flags_off = entries_off + entries_len;
        let flags_len = self.flags.len() as u64;
        for v in [
            matrix_off,
            matrix_len,
            fst_off,
            fst_len,
            entries_off,
            entries_len,
            flags_off,
            flags_len,
        ] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        debug_assert_eq!(out.len(), HEADER_LEN);
        for c in &self.matrix {
            out.extend_from_slice(&c.to_le_bytes());
        }
        out.extend_from_slice(&fst_bytes);
        out.extend_from_slice(&blob);
        out.extend_from_slice(&self.flags);
        Ok(out)
    }
}

/// Decodes the entry group at `offset` of an entries section.
pub(crate) fn decode_group(b: &[u8], offset: u64) -> Vec<Entry> {
    let mut i = offset as usize;
    if i.checked_add(2).is_none_or(|end| end > b.len()) {
        return Vec::new();
    }
    let count = u16_at(b, i) as usize;
    i += 2;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        if i.checked_add(7).is_none_or(|end| end > b.len()) {
            break;
        }
        let lid = u16_at(b, i);
        let rid = u16_at(b, i + 2);
        let cost = u16_at(b, i + 4) as i16;
        let len = b[i + 6] as usize;
        i += 7;
        let Some(end) = i.checked_add(len) else { break };
        let Some(s) = b.get(i..end) else { break };
        out.push(Entry {
            lid,
            rid,
            cost,
            surface: String::from_utf8_lossy(s).into_owned(),
        });
        i += len;
    }
    out
}

/// Sorts `entries` by reading, drops exact duplicates (same reading,
/// surface and ids; the cheapest stays) and encodes them: an fst from
/// reading to group offset, and the entry groups.
pub(crate) fn encode_lexicon(
    mut entries: Vec<(String, Entry)>,
) -> Result<(Vec<u8>, Vec<u8>), DictError> {
    entries.sort_by(|a, b| {
        a.0.as_bytes()
            .cmp(b.0.as_bytes())
            .then(a.1.cost.cmp(&b.1.cost))
    });
    let mut seen = std::collections::HashSet::new();
    entries.retain(|(r, e)| seen.insert((r.clone(), e.surface.clone(), e.lid, e.rid)));

    let mut blob = Vec::new();
    let mut map = fst::MapBuilder::memory();
    let mut i = 0;
    while i < entries.len() {
        let reading = entries[i].0.clone();
        let mut j = i;
        while j < entries.len() && entries[j].0 == reading {
            j += 1;
        }
        let group = &entries[i..(j.min(i + u16::MAX as usize))];
        map.insert(reading.as_bytes(), blob.len() as u64)
            .map_err(|e| DictError(e.to_string()))?;
        blob.extend_from_slice(&(group.len() as u16).to_le_bytes());
        for (_, e) in group {
            blob.extend_from_slice(&e.lid.to_le_bytes());
            blob.extend_from_slice(&e.rid.to_le_bytes());
            blob.extend_from_slice(&e.cost.to_le_bytes());
            blob.push(e.surface.len() as u8);
            blob.extend_from_slice(e.surface.as_bytes());
        }
        i = j;
    }
    let fst_bytes = map.into_inner().map_err(|e| DictError(e.to_string()))?;
    Ok((fst_bytes, blob))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let mut b = Builder::new(2, vec![0, 1, 2, 3], 1);
        b.set_flags(1, FLAG_ATTACH);
        b.add("かな", 1, 1, 100, "仮名");
        b.add("かな", 1, 1, 50, "かな");
        b.add("かな", 1, 1, 70, "仮名"); // duplicate, cheaper wins
        b.add("かんじ", 1, 1, 10, "漢字");
        let d = Dictionary::from_bytes(b.build().unwrap()).unwrap();
        assert_eq!(d.ids(), 2);
        assert_eq!(d.unknown_id(), 1);
        assert_eq!(d.conn(1, 0), 2);
        assert!(d.has_flags());
        assert_eq!(d.flags(1), FLAG_ATTACH);
        assert_eq!(d.flags(0), 0);
        assert_eq!(d.flags(99), 0);
        let e = d.lookup("かな");
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].surface, "かな");
        assert_eq!(e[1].cost, 70);
        assert_eq!(d.lookup("かんじ")[0].surface, "漢字");
        assert!(d.lookup("か").is_empty());
    }

    #[test]
    fn rejects_garbage() {
        assert!(Dictionary::from_bytes(b"nope".to_vec()).is_err());
    }
}
