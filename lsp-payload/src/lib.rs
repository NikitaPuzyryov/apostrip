//! A tiny compressed archive for the pinned LSP LV2 runtime.
//!
//! The single-file controller embeds the whole `lsp-plugins.lv2` bundle. The
//! payload is a simple length-prefixed list compressed with zstd rather than a
//! zip: the only consumer is the installer, so the format can stay
//! dependency-light and reproducible.
//!
//! Layout (little endian):
//!
//! ```text
//! "APSLSP02"
//! zstd frame of:
//!   "APSLSP01"
//!   u32 file_count
//!   per file:
//!     u32 path_len
//!     path bytes (UTF-8, '/' separators, relative)
//!     u64 data_len
//!     data bytes
//! ```
//!
//! `APSLSP01` archives without the outer compressed magic are still accepted.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use zstd::stream::{decode_all, encode_all};

pub const MAGIC: &[u8; 8] = b"APSLSP01";
const COMPRESSED_MAGIC: &[u8; 8] = b"APSLSP02";
const BLOB_MAGIC: &[u8; 8] = b"APSBLOB1";

#[derive(Debug, Default, Clone, Copy)]
pub struct ExtractReport {
    pub files: usize,
    pub bytes: u64,
}

/// Pack every file under `dir` into the compressed archive format. Paths are
/// sorted so the packaged controller is reproducible for an unchanged bundle.
pub fn pack_dir(dir: &Path) -> io::Result<Vec<u8>> {
    let mut files = Vec::new();
    collect(dir, dir, &mut files)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut raw = Vec::new();
    raw.extend_from_slice(MAGIC);
    raw.extend_from_slice(&(files.len() as u32).to_le_bytes());
    for (relative, bytes) in files {
        let path = relative.as_bytes();
        let path_len = u32::try_from(path.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path too long"))?;
        raw.extend_from_slice(&path_len.to_le_bytes());
        raw.extend_from_slice(path);
        raw.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        raw.extend_from_slice(&bytes);
    }

    let mut out = Vec::new();
    out.extend_from_slice(COMPRESSED_MAGIC);
    out.extend_from_slice(&zstd_compress(&raw)?);
    Ok(out)
}

/// Compress a standalone embedded blob (the APO DLL) with zstd.
pub fn compress_blob(data: &[u8]) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    out.extend_from_slice(BLOB_MAGIC);
    out.extend_from_slice(&zstd_compress(data)?);
    Ok(out)
}

/// Decompress a blob produced by [`compress_blob`].
pub fn decompress_blob(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let magic = bytes.get(..8).ok_or("embedded payload is truncated")?;
    if magic != BLOB_MAGIC {
        return Err("embedded payload has an unknown magic".to_string());
    }
    zstd_decompress(&bytes[8..]).map_err(|e| format!("cannot decompress embedded payload: {e}"))
}

fn zstd_compress(data: &[u8]) -> io::Result<Vec<u8>> {
    encode_all(data, 22)
}

fn zstd_decompress(data: &[u8]) -> io::Result<Vec<u8>> {
    decode_all(data)
}

fn collect(base: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) -> io::Result<()> {
    let mut entries = fs::read_dir(dir)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let metadata = entry.metadata()?;
        if metadata.is_dir() {
            collect(base, &path, out)?;
        } else if metadata.is_file() {
            let relative = path.strip_prefix(base).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidInput, "file is outside the bundle")
            })?;
            let mut key = String::new();
            for component in relative.components() {
                let Component::Normal(part) = component else {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "unexpected path component in the bundle",
                    ));
                };
                if !key.is_empty() {
                    key.push('/');
                }
                key.push_str(&part.to_string_lossy());
            }
            out.push((key, fs::read(&path)?));
        }
    }
    Ok(())
}

/// Extract an archive into `dest`. Existing files are overwritten; the caller
/// is responsible for choosing an empty version directory and for replacing
/// the `current` pointer.
pub fn extract(bytes: &[u8], dest: &Path) -> Result<ExtractReport, String> {
    let magic = bytes.get(..8).ok_or("LSP payload is truncated")?;
    if magic == COMPRESSED_MAGIC {
        let raw = zstd_decompress(&bytes[8..])
            .map_err(|e| format!("cannot decompress LSP payload: {e}"))?;
        return extract_raw(&raw, dest);
    }
    if magic == MAGIC {
        return extract_raw(bytes, dest);
    }
    Err("LSP payload has an unknown magic".to_string())
}

fn extract_raw(bytes: &[u8], dest: &Path) -> Result<ExtractReport, String> {
    let mut cursor = Cursor::new(bytes);
    let magic = cursor.take(8).ok_or("LSP payload is truncated")?;
    if magic != MAGIC {
        return Err("LSP payload has an unknown magic".to_string());
    }
    let count = cursor.u32().ok_or("LSP payload has no file count")? as usize;
    if count > 100_000 {
        return Err(format!("LSP payload claims {count} files"));
    }
    let mut report = ExtractReport::default();
    fs::create_dir_all(dest).map_err(|e| format!("cannot create {}: {e}", dest.display()))?;

    for _ in 0..count {
        let path_len = cursor.u32().ok_or("LSP payload path is truncated")? as usize;
        let path_bytes = cursor
            .take(path_len)
            .ok_or("LSP payload path is truncated")?;
        let path = std::str::from_utf8(path_bytes)
            .map_err(|_| "LSP payload contains a non-UTF-8 path".to_string())?;
        let length = cursor.u64().ok_or("LSP payload file size is truncated")? as usize;
        let data = cursor
            .take(length)
            .ok_or("LSP payload file data is truncated")?;

        let target =
            safe_relative(path).ok_or_else(|| format!("LSP payload path is unsafe: {path:?}"))?;
        let target = dest.join(target);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
        fs::write(&target, data).map_err(|e| format!("cannot write {}: {e}", target.display()))?;
        report.files += 1;
        report.bytes += length as u64;
    }
    if !cursor.is_empty() {
        return Err("LSP payload has trailing bytes".to_string());
    }
    Ok(report)
}

fn safe_relative(path: &str) -> Option<PathBuf> {
    if path.is_empty() {
        return None;
    }
    let mut result = PathBuf::new();
    for component in Path::new(path).components() {
        match component {
            Component::Normal(part) => result.push(part),
            Component::CurDir => {}
            _ => return None,
        }
    }
    if result.as_os_str().is_empty() {
        None
    } else {
        Some(result)
    }
}

struct Cursor<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }

    fn take(&mut self, length: usize) -> Option<&'a [u8]> {
        let end = self.offset.checked_add(length)?;
        let value = self.bytes.get(self.offset..end)?;
        self.offset = end;
        Some(value)
    }

    fn u32(&mut self) -> Option<u32> {
        let bytes = self.take(4)?;
        Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn u64(&mut self) -> Option<u64> {
        let bytes = self.take(8)?;
        Some(u64::from_le_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]))
    }

    fn is_empty(&self) -> bool {
        self.offset == self.bytes.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "apostrip-lsp-payload-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn packs_and_extracts_a_tree() {
        let source = temp_dir("source");
        let target = temp_dir("target");
        fs::create_dir_all(source.join("sub")).unwrap();
        fs::write(source.join("manifest.ttl"), b"manifest").unwrap();
        fs::write(source.join("sub").join("plugin.ttl"), b"plugin").unwrap();
        fs::write(source.join("sub").join("dll.bin"), b"\x00\x01\x02").unwrap();

        let archive = pack_dir(&source).unwrap();
        assert_eq!(&archive[..8], COMPRESSED_MAGIC);
        let report = extract(&archive, &target).unwrap();
        assert_eq!(report.files, 3);
        assert_eq!(fs::read(target.join("manifest.ttl")).unwrap(), b"manifest");
        assert_eq!(
            fs::read(target.join("sub").join("plugin.ttl")).unwrap(),
            b"plugin"
        );
        assert_eq!(
            fs::read(target.join("sub").join("dll.bin")).unwrap(),
            b"\x00\x01\x02"
        );

        let _ = fs::remove_dir_all(&source);
        let _ = fs::remove_dir_all(&target);
    }

    #[test]
    fn rejects_traversal_and_bad_magic() {
        let target = temp_dir("unsafe");
        let mut archive = Vec::new();
        archive.extend_from_slice(MAGIC);
        archive.extend_from_slice(&1u32.to_le_bytes());
        let path = b"../escape";
        archive.extend_from_slice(&(path.len() as u32).to_le_bytes());
        archive.extend_from_slice(path);
        archive.extend_from_slice(&1u64.to_le_bytes());
        archive.push(b'x');
        assert!(extract(&archive, &target).is_err());

        assert!(extract(b"not an archive", &target).is_err());
        let _ = fs::remove_dir_all(&target);
    }

    #[test]
    fn compresses_blobs() {
        let data = vec![b'A'; 4096];
        let packed = compress_blob(&data).unwrap();
        assert_eq!(&packed[..8], BLOB_MAGIC);
        assert!(packed.len() < data.len());
        assert_eq!(decompress_blob(&packed).unwrap(), data);
        assert!(decompress_blob(b"not a blob").is_err());
    }
}
