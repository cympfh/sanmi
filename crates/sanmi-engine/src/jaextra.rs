//! The supplementary Japanese dictionary (`sanmi-ja-extra.dict`).
//!
//! Words from SudachiDict that the Mozc dictionary (`sanmi.dict`) lacks:
//! recent words and proper nouns. Built by `sanmi-dictgen --ja-extra`. The
//! entries use the POS ids of `sanmi.dict` (its connection matrix scores
//! them), so a file only fits the main dictionary it was built against;
//! [`ExtraDictionary::fits`] checks the id count.
//!
//! Layout (little endian):
//! ```text
//! magic "SANMIJEX" | format u32 | ids u32
//! sha256 [32] of everything after the header
//! meta_len u32 | fst_len u64 | entries_len u64
//! meta:    UTF-8 "key=value" lines (source, version, edition, rev, entries, mozc, license)
//! fst:     reading (UTF-8 hiragana) -> byte offset of its group in entries
//! entries: as in sanmi.dict (count u16, then lid u16, rid u16, cost i16, len u8, surface)
//! ```

use std::fmt;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sha2::{Digest, Sha256};

use crate::dict::{
    decode_group, encode_lexicon, u32_at, u64_at, Backing, DictError, Dictionary, Entry, Slice,
};

const MAGIC: &[u8; 8] = b"SANMIJEX";
const FORMAT: u32 = 1;
pub const HEADER_LEN: usize = 8 + 4 + 4 + 32 + 4 + 8 + 8;
/// File name, both next to the DLL and in `%APPDATA%\sanmi`.
pub const FILE_NAME: &str = "sanmi-ja-extra.dict";
/// The user's own word list (`sanmi-dict` repository): the same format,
/// built by `sanmi-dictgen --words`, ranked below every other candidate.
pub const WORDS_FILE_NAME: &str = "sanmi-dict.dict";

/// `sanmi-dict-zh.dict` / `sanmi-dict-en.dict`: the Chinese and English
/// words of sanmi-dict, in the same container as [`WORDS_FILE_NAME`] (the
/// reading is the toneless pinyin / the typed keys; the POS ids are
/// unused, so the files fit any main dictionary).
pub const WORDS_ZH_FILE_NAME: &str = "sanmi-dict-zh.dict";
pub const WORDS_EN_FILE_NAME: &str = "sanmi-dict-en.dict";

/// The `key=value` metadata of a file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Meta {
    pairs: Vec<(String, String)>,
}

impl Meta {
    pub fn new() -> Self {
        Meta::default()
    }

    pub fn set(&mut self, key: &str, value: &str) {
        let value = value.replace(['\n', '\r'], " ");
        match self.pairs.iter_mut().find(|(k, _)| k == key) {
            Some(p) => p.1 = value,
            None => self.pairs.push((key.to_string(), value)),
        }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.pairs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    pub fn pairs(&self) -> &[(String, String)] {
        &self.pairs
    }

    /// Source release (SudachiDict `YYYYMMDD`, maybe with a `.N` suffix).
    pub fn version(&self) -> &str {
        self.get("version").unwrap_or("")
    }

    /// Revision of the build rules (filters and costs).
    pub fn rev(&self) -> u32 {
        self.get("rev").and_then(|v| v.parse().ok()).unwrap_or(0)
    }

    /// Sort key: newer source release, then newer build rules.
    pub fn freshness(&self) -> (String, u32) {
        (self.version().to_string(), self.rev())
    }

    fn encode(&self) -> String {
        self.pairs
            .iter()
            .map(|(k, v)| format!("{k}={v}\n"))
            .collect()
    }

    fn decode(s: &str) -> Self {
        let mut m = Meta::new();
        for line in s.lines() {
            if let Some((k, v)) = line.split_once('=') {
                m.set(k.trim(), v.trim());
            }
        }
        m
    }
}

/// A loaded supplementary dictionary.
pub struct ExtraDictionary {
    data: Arc<Backing>,
    ids: usize,
    meta: Meta,
    fst: fst::raw::Fst<Slice>,
    entries: Range<usize>,
}

impl fmt::Debug for ExtraDictionary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExtraDictionary")
            .field("ids", &self.ids)
            .field("readings", &self.fst.len())
            .field("meta", &self.meta)
            .finish()
    }
}

impl ExtraDictionary {
    /// Memory-maps a file. The structure is checked, the checksum is not
    /// (see [`verify`]; the IME loads the file in every process).
    pub fn open(path: &Path) -> Result<Self, DictError> {
        let file =
            std::fs::File::open(path).map_err(|e| DictError(format!("{}: {e}", path.display())))?;
        // SAFETY: read-only; the file is replaced only by renaming
        // (settings screen, installer), never written in place.
        let mmap = unsafe { memmap2::Mmap::map(&file) }
            .map_err(|e| DictError(format!("{}: {e}", path.display())))?;
        Self::from_backing(Backing::Mmap(mmap))
    }

    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, DictError> {
        Self::from_backing(Backing::Owned(bytes))
    }

    fn from_backing(backing: Backing) -> Result<Self, DictError> {
        let b = backing.as_ref();
        let (ids, meta, fst_range, entries) = parse_header(b)?;
        let data = Arc::new(backing);
        let fst = fst::raw::Fst::new(Slice {
            data: data.clone(),
            range: fst_range,
        })
        .map_err(|e| DictError(e.to_string()))?;
        Ok(ExtraDictionary {
            data,
            ids,
            meta,
            fst,
            entries,
        })
    }

    pub fn meta(&self) -> &Meta {
        &self.meta
    }

    /// POS id count of the main dictionary this file was built against.
    pub fn ids(&self) -> usize {
        self.ids
    }

    /// True if the entries' POS ids belong to `main`.
    pub fn fits(&self, main: &Dictionary) -> bool {
        self.ids == main.ids()
    }

    /// Number of readings.
    pub fn readings(&self) -> usize {
        self.fst.len()
    }

    pub fn fst(&self) -> &fst::raw::Fst<Slice> {
        &self.fst
    }

    fn bytes(&self) -> &[u8] {
        self.data.as_ref().as_ref()
    }

    pub fn entries_at(&self, offset: u64) -> Vec<Entry> {
        decode_group(&self.bytes()[self.entries.clone()], offset)
    }

    pub fn lookup(&self, reading: &str) -> Vec<Entry> {
        match self.fst.get(reading.as_bytes()) {
            Some(out) => self.entries_at(out.value()),
            None => Vec::new(),
        }
    }

    /// True if some reading starts with `prefix` (a path of the fst).
    pub fn has_prefix(&self, prefix: &str) -> bool {
        let mut node = self.fst.root();
        for &b in prefix.as_bytes() {
            match node.find_input(b) {
                Some(i) => node = self.fst.node(node.transition(i).addr),
                None => return false,
            }
        }
        true
    }

    /// Every `(reading, entry)`, in reading order (for small word lists:
    /// the English and Chinese parts of sanmi-dict).
    pub fn all_entries(&self) -> Vec<(String, Entry)> {
        use fst::Streamer;
        let mut out = Vec::new();
        let mut stream = self.fst.stream();
        while let Some((key, value)) = stream.next() {
            let reading = String::from_utf8_lossy(key).into_owned();
            for e in self.entries_at(value.value()) {
                out.push((reading.clone(), e));
            }
        }
        out
    }
}

fn parse_header(b: &[u8]) -> Result<(usize, Meta, Range<usize>, Range<usize>), DictError> {
    if b.len() < HEADER_LEN || &b[..8] != MAGIC {
        return Err(DictError("not a sanmi extra dictionary".into()));
    }
    let format = u32_at(b, 8);
    if format != FORMAT {
        return Err(DictError(format!("unsupported extra format {format}")));
    }
    let ids = u32_at(b, 12) as usize;
    let meta_len = u32_at(b, 48) as usize;
    let fst_len = u64_at(b, 52) as usize;
    let entries_len = u64_at(b, 60) as usize;
    let meta_end = HEADER_LEN
        .checked_add(meta_len)
        .ok_or_else(|| DictError("bad meta size".into()))?;
    let fst_end = meta_end
        .checked_add(fst_len)
        .ok_or_else(|| DictError("bad fst size".into()))?;
    let end = fst_end
        .checked_add(entries_len)
        .ok_or_else(|| DictError("bad entries size".into()))?;
    if end != b.len() {
        return Err(DictError("truncated or padded file".into()));
    }
    let meta =
        std::str::from_utf8(&b[HEADER_LEN..meta_end]).map_err(|_| DictError("bad meta".into()))?;
    Ok((ids, Meta::decode(meta), meta_end..fst_end, fst_end..end))
}

/// Reads only the metadata of a file (cheap: no fst, no checksum).
pub fn read_meta(path: &Path) -> Result<Meta, DictError> {
    use std::io::Read;
    let mut f =
        std::fs::File::open(path).map_err(|e| DictError(format!("{}: {e}", path.display())))?;
    let mut head = vec![0u8; HEADER_LEN];
    f.read_exact(&mut head)
        .map_err(|_| DictError("not a sanmi extra dictionary".into()))?;
    if &head[..8] != MAGIC {
        return Err(DictError("not a sanmi extra dictionary".into()));
    }
    let meta_len = (u32_at(&head, 48) as usize).min(1 << 16);
    let mut meta = vec![0u8; meta_len];
    f.read_exact(&mut meta)
        .map_err(|_| DictError("truncated file".into()))?;
    Ok(Meta::decode(&String::from_utf8_lossy(&meta)))
}

/// Full check of file bytes: structure, checksum and the fst. Returns the
/// metadata. The settings screen runs it on a download before using it.
pub fn verify(b: &[u8]) -> Result<Meta, DictError> {
    let (_, meta, _, _) = parse_header(b)?;
    let sum = Sha256::digest(&b[HEADER_LEN..]);
    if sum.as_slice() != &b[16..48] {
        return Err(DictError("checksum mismatch".into()));
    }
    ExtraDictionary::from_bytes(b.to_vec())?;
    Ok(meta)
}

/// Hex SHA-256 of bytes (for `.sha256` files).
pub fn sha256_hex(b: &[u8]) -> String {
    Sha256::digest(b)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}

/// Where the dictionary in use comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Next to the DLL (`%ProgramFiles%\sanmi`), shipped with the install.
    Installed,
    /// `%APPDATA%\sanmi`, fetched by the settings screen (辞書を更新).
    User,
}

/// A dictionary found on disk.
#[derive(Debug)]
pub struct Found {
    pub source: Source,
    pub path: PathBuf,
    pub dict: ExtraDictionary,
}

/// Opens the file to use: the user's copy if it is newer than the
/// installed one (release, then build rules), else the installed one; a
/// file that does not open or does not fit `main` is skipped.
pub fn load_best(
    installed: Option<&Path>,
    user: Option<&Path>,
    main: Option<&Dictionary>,
) -> Option<Found> {
    let mut cands: Vec<(Source, &Path, (String, u32))> = Vec::new();
    for (source, p) in [(Source::Installed, installed), (Source::User, user)] {
        if let Some(p) = p {
            if let Ok(m) = read_meta(p) {
                cands.push((source, p, m.freshness()));
            }
        }
    }
    // Newest first; on a tie the installed copy (it is updated with sanmi).
    cands.sort_by(|a, b| {
        b.2.cmp(&a.2)
            .then((a.0 == Source::User).cmp(&(b.0 == Source::User)))
    });
    for (source, p, _) in cands {
        match ExtraDictionary::open(p) {
            Ok(d) if main.is_none_or(|m| d.fits(m)) => {
                return Some(Found {
                    source,
                    path: p.to_path_buf(),
                    dict: d,
                })
            }
            _ => continue,
        }
    }
    None
}

/// Installs downloaded bytes as `dir/sanmi-ja-extra.dict`: checks them
/// ([`verify`], and the POS ids against `main`), writes a temporary file,
/// then swaps it in by renaming. A file in use (memory-mapped by the IME
/// in running apps) cannot be overwritten on Windows, but it can be
/// renamed: it moves aside as `*.old-<n>` and is deleted on a later run
/// once no app maps it. Returns the new file's metadata.
pub fn install_user_copy(
    dir: &Path,
    bytes: &[u8],
    main: Option<&Dictionary>,
) -> Result<Meta, DictError> {
    install_user_copy_as(dir, FILE_NAME, bytes, main)
}

/// [`install_user_copy`] for any of the dictionary files
/// ([`FILE_NAME`], [`WORDS_FILE_NAME`]).
pub fn install_user_copy_as(
    dir: &Path,
    file_name: &str,
    bytes: &[u8],
    main: Option<&Dictionary>,
) -> Result<Meta, DictError> {
    let meta = verify(bytes)?;
    if let Some(m) = main {
        let ids = u32_at(bytes, 12) as usize;
        if ids != m.ids() {
            return Err(DictError(format!(
                "built for {ids} POS ids, the installed sanmi.dict has {}",
                m.ids()
            )));
        }
    }
    let io = |e: std::io::Error| DictError(e.to_string());
    std::fs::create_dir_all(dir).map_err(io)?;
    cleanup_old_as(dir, file_name);
    let target = dir.join(file_name);
    let tmp = dir.join(format!("{file_name}.download"));
    std::fs::write(&tmp, bytes).map_err(io)?;
    if target.exists() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let aside = dir.join(format!("{file_name}.old-{stamp}"));
        if let Err(e) = std::fs::rename(&target, &aside) {
            let _ = std::fs::remove_file(&tmp);
            return Err(io(e));
        }
    }
    if let Err(e) = std::fs::rename(&tmp, &target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(io(e));
    }
    Ok(meta)
}

/// Deletes copies moved aside by [`install_user_copy`] (those still mapped
/// by some app stay until a later run).
pub fn cleanup_old(dir: &Path) {
    cleanup_old_as(dir, FILE_NAME);
}

/// [`cleanup_old`] for any of the dictionary files.
pub fn cleanup_old_as(dir: &Path, file_name: &str) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let prefix = format!("{file_name}.old-");
    for e in rd.flatten() {
        if e.file_name().to_string_lossy().starts_with(&prefix) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Builds a file.
pub struct ExtraBuilder {
    ids: usize,
    meta: Meta,
    entries: Vec<(String, Entry)>,
}

impl ExtraBuilder {
    /// `ids`: POS id count of the main dictionary the entries' ids refer to.
    pub fn new(ids: usize, meta: Meta) -> Self {
        ExtraBuilder {
            ids,
            meta,
            entries: Vec::new(),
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
        let meta = self.meta.encode();
        let mut body = Vec::with_capacity(meta.len() + fst_bytes.len() + blob.len());
        body.extend_from_slice(meta.as_bytes());
        body.extend_from_slice(&fst_bytes);
        body.extend_from_slice(&blob);
        let mut out = Vec::with_capacity(HEADER_LEN + body.len());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&FORMAT.to_le_bytes());
        out.extend_from_slice(&(self.ids as u32).to_le_bytes());
        out.extend_from_slice(&Sha256::digest(&body));
        out.extend_from_slice(&(meta.len() as u32).to_le_bytes());
        out.extend_from_slice(&(fst_bytes.len() as u64).to_le_bytes());
        out.extend_from_slice(&(blob.len() as u64).to_le_bytes());
        debug_assert_eq!(out.len(), HEADER_LEN);
        out.extend_from_slice(&body);
        Ok(out)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn sample(version: &str, rev: u32) -> Vec<u8> {
        let mut meta = Meta::new();
        meta.set("source", "SudachiDict");
        meta.set("version", version);
        meta.set("rev", &rev.to_string());
        let mut b = ExtraBuilder::new(5, meta);
        b.add("ちいかわ", 1, 1, 9000, "ちいかわ");
        b.add("きめつのやいば", 1, 1, 9500, "鬼滅の刃");
        b.build().unwrap()
    }

    #[test]
    fn roundtrip_and_verify() {
        let bytes = sample("20261015", 1);
        let meta = verify(&bytes).unwrap();
        assert_eq!(meta.version(), "20261015");
        assert_eq!(meta.rev(), 1);
        let d = ExtraDictionary::from_bytes(bytes).unwrap();
        assert_eq!(d.ids(), 5);
        assert_eq!(d.readings(), 2);
        assert_eq!(d.lookup("きめつのやいば")[0].surface, "鬼滅の刃");
        assert!(d.lookup("きめつ").is_empty());
    }

    #[test]
    fn detects_corruption() {
        let mut bytes = sample("20261015", 1);
        let n = bytes.len();
        bytes[n - 1] ^= 1;
        assert!(verify(&bytes).is_err());
        bytes.truncate(n - 3);
        assert!(ExtraDictionary::from_bytes(bytes).is_err());
        assert!(ExtraDictionary::from_bytes(b"SANMIDIC".to_vec()).is_err());
    }

    #[test]
    fn freshness_orders_versions() {
        let a = verify(&sample("20260723", 3)).unwrap();
        let b = verify(&sample("20261015", 1)).unwrap();
        let c = verify(&sample("20261015", 2)).unwrap();
        assert!(a.freshness() < b.freshness());
        assert!(b.freshness() < c.freshness());
    }

    #[test]
    fn user_copy_wins_only_when_newer() {
        let dir = std::env::temp_dir().join(format!("sanmi-jex-pick-{}", std::process::id()));
        let inst = dir.join("inst");
        let user = dir.join("user");
        std::fs::create_dir_all(&inst).unwrap();
        std::fs::write(inst.join(FILE_NAME), sample("20261015", 1)).unwrap();
        let ip = inst.join(FILE_NAME);
        let up = user.join(FILE_NAME);
        // No user copy yet.
        let f = load_best(Some(&ip), Some(&up), None).unwrap();
        assert_eq!(f.source, Source::Installed);
        // Same release: the installed one.
        install_user_copy(&user, &sample("20261015", 1), None).unwrap();
        assert_eq!(
            load_best(Some(&ip), Some(&up), None).unwrap().source,
            Source::Installed
        );
        // Newer release: the user's, replacing the open (mapped) file.
        let open = ExtraDictionary::open(&up).unwrap();
        install_user_copy(&user, &sample("20270115", 1), None).unwrap();
        let f = load_best(Some(&ip), Some(&up), None).unwrap();
        assert_eq!(f.source, Source::User);
        assert_eq!(f.dict.meta().version(), "20270115");
        assert_eq!(open.meta().version(), "20261015");
        drop(open);
        // A corrupt download is refused and leaves the file in place.
        let mut bad = sample("20280101", 1);
        let n = bad.len();
        bad[n - 1] ^= 1;
        assert!(install_user_copy(&user, &bad, None).is_err());
        assert_eq!(read_meta(&up).unwrap().version(), "20270115");
        cleanup_old(&user);
        let left: Vec<_> = std::fs::read_dir(&user).unwrap().flatten().collect();
        assert_eq!(left.len(), 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn meta_from_file() {
        let dir = std::env::temp_dir().join(format!("sanmi-jex-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(FILE_NAME);
        std::fs::write(&p, sample("20261015", 1)).unwrap();
        assert_eq!(read_meta(&p).unwrap().version(), "20261015");
        assert_eq!(ExtraDictionary::open(&p).unwrap().readings(), 2);
        std::fs::remove_dir_all(&dir).ok();
    }
}
