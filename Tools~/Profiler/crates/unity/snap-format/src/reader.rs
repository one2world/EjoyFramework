use crate::entries::{EntryFormat, EntryType};
use crate::types::{
    BLOCK_SECTION_VERSION, CHAPTER_SECTION_VERSION, DIRECTORY_SIGNATURE, FOOTER_SIGNATURE,
    HEADER_SIGNATURE,
};
use byteorder::{LittleEndian, ReadBytesExt};
use memmap2::Mmap;
use std::fs::File;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ReadError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("File is too small ({0} bytes) to be a valid Unity .snap file")]
    FileTooSmall(usize),
    #[error("Invalid header signature: expected 0xAEABCDCD, got 0x{0:08X}")]
    InvalidHeaderSignature(u32),
    #[error("Invalid footer signature: expected 0xABCDCDAE, got 0x{0:08X}")]
    InvalidFooterSignature(u32),
    #[error("Invalid directory offset: {0} (file size {1})")]
    InvalidDirectoryOffset(i64, usize),
    #[error("Invalid directory signature: expected 0xCDCDAEAB, got 0x{0:08X}")]
    InvalidDirectorySignature(u32),
    #[error("Invalid chapter section version: expected 0x20170724, got 0x{0:08X}")]
    InvalidChapterSectionVersion(u32),
    #[error("Invalid block section version: expected 0x20170724, got 0x{0:08X}")]
    InvalidBlockSectionVersion(u32),
    #[error("Corrupted block or chapter offset at {0}")]
    CorruptedOffset(&'static str),
    #[error("Invalid entry format value: {0}")]
    InvalidEntryFormat(u16),
}

enum BackingStore {
    Mmap(Mmap),
    Bytes(Arc<[u8]>),
}

impl AsRef<[u8]> for BackingStore {
    fn as_ref(&self) -> &[u8] {
        match self {
            BackingStore::Mmap(m) => m.as_ref(),
            BackingStore::Bytes(b) => b.as_ref(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct DataBlock {
    pub chunk_size: u64,
    pub total_bytes: u64,
    pub chunk_offsets: Vec<u64>,
}

#[derive(Clone, Debug)]
pub struct ChapterInfo {
    pub format: EntryFormat,
    pub block_index: u32,
    pub entries_meta: u32,
    pub header_meta: u64,
    /// Present when `format == EntryFormat::DynamicSizeElementArray`: length is `count + 1`.
    pub dynamic_offsets: Vec<u64>,
}

impl Default for ChapterInfo {
    fn default() -> Self {
        Self {
            format: EntryFormat::Undefined,
            block_index: 0,
            entries_meta: 0,
            header_meta: 0,
            dynamic_offsets: Vec::new(),
        }
    }
}

impl ChapterInfo {
    pub fn count(&self) -> usize {
        match self.format {
            EntryFormat::Undefined => 0,
            EntryFormat::SingleElement => 1,
            EntryFormat::ConstantSizeElementArray => self.header_meta as usize,
            EntryFormat::DynamicSizeElementArray => self.entries_meta as usize,
        }
    }
}

pub struct SnapshotReader {
    path: Option<PathBuf>,
    store: BackingStore,
    format_version: u32,
    blocks: Vec<DataBlock>,
    chapters: Vec<ChapterInfo>,
}

impl SnapshotReader {
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self, ReadError> {
        let path_buf = path.as_ref().to_path_buf();
        let file = File::open(&path_buf)?;
        let mmap = unsafe { Mmap::map(&file)? };
        Self::from_backing(Some(path_buf), BackingStore::Mmap(mmap))
    }

    pub fn from_bytes(bytes: impl Into<Arc<[u8]>>) -> Result<Self, ReadError> {
        Self::from_backing(None, BackingStore::Bytes(bytes.into()))
    }

    fn from_backing(path: Option<PathBuf>, store: BackingStore) -> Result<Self, ReadError> {
        let data = store.as_ref();
        let file_len = data.len();
        if file_len < 32 {
            return Err(ReadError::FileTooSmall(file_len));
        }

        let header_sig = read_u32_at(data, 0).ok_or(ReadError::CorruptedOffset("header"))?;
        if header_sig != HEADER_SIGNATURE {
            return Err(ReadError::InvalidHeaderSignature(header_sig));
        }

        let footer_sig =
            read_u32_at(data, file_len - 4).ok_or(ReadError::CorruptedOffset("footer_sig"))?;
        if footer_sig != FOOTER_SIGNATURE {
            return Err(ReadError::InvalidFooterSignature(footer_sig));
        }

        let dir_offset =
            read_i64_at(data, file_len - 12).ok_or(ReadError::CorruptedOffset("dir_offset"))?;
        if dir_offset <= 0 || (dir_offset as usize) + 20 > file_len {
            return Err(ReadError::InvalidDirectoryOffset(dir_offset, file_len));
        }
        let dir_pos = dir_offset as usize;

        let dir_sig = read_u32_at(data, dir_pos).ok_or(ReadError::CorruptedOffset("dir_sig"))?;
        if dir_sig != DIRECTORY_SIGNATURE {
            return Err(ReadError::InvalidDirectorySignature(dir_sig));
        }

        let chapter_ver =
            read_u32_at(data, dir_pos + 4).ok_or(ReadError::CorruptedOffset("chapter_ver"))?;
        if chapter_ver != CHAPTER_SECTION_VERSION {
            return Err(ReadError::InvalidChapterSectionVersion(chapter_ver));
        }

        let blocks_section_offset =
            read_u64_at(data, dir_pos + 8).ok_or(ReadError::CorruptedOffset("blocks_sec"))? as usize;
        if blocks_section_offset > file_len - 8 {
            return Err(ReadError::CorruptedOffset("blocks_section_offset out of range"));
        }

        let raw_entries_count =
            read_i32_at(data, dir_pos + 16).ok_or(ReadError::CorruptedOffset("entries_count"))?;
        if raw_entries_count < 0 {
            return Err(ReadError::CorruptedOffset("negative entries_count"));
        }
        let effective_entries = (raw_entries_count as usize).min(EntryType::COUNT);
        if dir_pos
            .checked_add(20 + effective_entries * 8)
            .is_none_or(|end| end > file_len)
        {
            return Err(ReadError::CorruptedOffset("chapter directory out of bounds"));
        }

        // Parse Block Directory
        let block_ver = read_u32_at(data, blocks_section_offset)
            .ok_or(ReadError::CorruptedOffset("block_ver"))?;
        if block_ver != BLOCK_SECTION_VERSION {
            return Err(ReadError::InvalidBlockSectionVersion(block_ver));
        }
        let num_blocks = read_i32_at(data, blocks_section_offset + 4)
            .ok_or(ReadError::CorruptedOffset("num_blocks"))?;
        if num_blocks <= 0 {
            return Err(ReadError::CorruptedOffset("num_blocks <= 0"));
        }
        let num_blocks = num_blocks as usize;
        if blocks_section_offset
            .checked_add(8usize.saturating_add(num_blocks.saturating_mul(8)))
            .is_none_or(|end| end > file_len)
        {
            return Err(ReadError::CorruptedOffset("block directory out of bounds"));
        }
        let mut blocks = Vec::with_capacity(num_blocks);
        for b_idx in 0..num_blocks {
            let block_hdr_off = read_i64_at(data, blocks_section_offset + 8 + b_idx * 8)
                .ok_or(ReadError::CorruptedOffset("block_hdr_off"))?;
            if block_hdr_off <= 0 || (block_hdr_off as usize) + 16 > file_len {
                return Err(ReadError::CorruptedOffset("block_hdr_off out of bounds"));
            }
            let bpos = block_hdr_off as usize;
            let chunk_size =
                read_u64_at(data, bpos).ok_or(ReadError::CorruptedOffset("chunk_size"))?;
            let total_bytes =
                read_u64_at(data, bpos + 8).ok_or(ReadError::CorruptedOffset("total_bytes"))?;
            let offset_count = if total_bytes == 0 || chunk_size == 0 {
                0
            } else {
                (total_bytes / chunk_size) + u64::from(total_bytes % chunk_size != 0)
            };
            if total_bytes > file_len as u64 || (total_bytes > 0 && chunk_size == 0)
                || offset_count > ((file_len - bpos - 16) / 8) as u64 {
                return Err(ReadError::CorruptedOffset("invalid chunk table"));
            }
            let offset_count = offset_count as usize;

            let mut chunk_offsets = Vec::with_capacity(offset_count);
            for c_idx in 0..offset_count {
                let coff = read_u64_at(data, bpos + 16 + c_idx * 8)
                    .ok_or(ReadError::CorruptedOffset("chunk_offset"))?;
                chunk_offsets.push(coff);
            }
            blocks.push(DataBlock {
                chunk_size,
                total_bytes,
                chunk_offsets,
            });
        }

        // Parse Chapters
        let mut chapters = vec![ChapterInfo::default(); EntryType::COUNT];
        for e_idx in 0..effective_entries {
            let ch_off = read_i64_at(data, dir_pos + 20 + e_idx * 8)
                .ok_or(ReadError::CorruptedOffset("chapter_offset"))?;
            if ch_off == 0 {
                continue;
            }
            if ch_off < 0 || (ch_off as usize) + 18 > file_len {
                return Err(ReadError::CorruptedOffset("chapter_offset out of bounds"));
            }
            let cpos = ch_off as usize;
            let fmt_raw = read_u16_at(data, cpos).ok_or(ReadError::CorruptedOffset("fmt"))?;
            let format =
                EntryFormat::from_u16(fmt_raw).ok_or(ReadError::InvalidEntryFormat(fmt_raw))?;
            let block_index =
                read_u32_at(data, cpos + 2).ok_or(ReadError::CorruptedOffset("block_index"))?;
            let entries_meta =
                read_u32_at(data, cpos + 6).ok_or(ReadError::CorruptedOffset("entries_meta"))?;
            let header_meta =
                read_u64_at(data, cpos + 10).ok_or(ReadError::CorruptedOffset("header_meta"))?;

            let mut dynamic_offsets = Vec::new();
            if format == EntryFormat::DynamicSizeElementArray {
                let n = entries_meta as usize;
                let table_bytes = n.checked_add(1).and_then(|v| v.checked_mul(8))
                    .ok_or(ReadError::CorruptedOffset("dynamic_offsets overflow"))?;
                if table_bytes > file_len - cpos - 10 {
                    return Err(ReadError::CorruptedOffset("dynamic_offsets EOF"));
                }
                dynamic_offsets.reserve(n + 1);
                for k in 0..=n {
                    let off = read_i64_at(data, cpos + 10 + k * 8)
                        .ok_or(ReadError::CorruptedOffset("dyn_offset"))?;
                    if off < 0 || off as u64 > file_len as u64 || dynamic_offsets.last().is_some_and(|prev| *prev > off as u64) {
                        return Err(ReadError::CorruptedOffset("invalid dynamic interval"));
                    }
                    dynamic_offsets.push(off as u64);
                }
            }

            chapters[e_idx] = ChapterInfo {
                format,
                block_index,
                entries_meta,
                header_meta,
                dynamic_offsets,
            };
        }

        let mut reader = Self {
            path,
            store,
            format_version: 0,
            blocks,
            chapters,
        };

        reader.format_version = reader
            .read_single_u32(EntryType::Metadata_Version)?
            .unwrap_or(0);

        Ok(reader)
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn file_size(&self) -> usize {
        self.store.as_ref().len()
    }

    pub fn format_version(&self) -> u32 {
        self.format_version
    }

    pub fn blocks(&self) -> &[DataBlock] {
        &self.blocks
    }

    pub fn chapter(&self, entry: EntryType) -> &ChapterInfo {
        &self.chapters[entry as usize]
    }

    pub fn has_entry(&self, entry: EntryType) -> bool {
        let ch = self.chapter(entry);
        ch.format != EntryFormat::Undefined && ch.count() > 0
    }

    pub fn entry_count(&self, entry: EntryType) -> usize {
        self.chapter(entry).count()
    }

    /// Reads `[logical_offset .. logical_offset + len)` from `blocks[block_index]` across interleaved chunks.
    pub fn read_block_range(
        &self,
        block_index: usize,
        logical_offset: u64,
        len: usize,
    ) -> Result<Vec<u8>, ReadError> {
        if len == 0 {
            return Ok(Vec::new());
        }
        let block = self
            .blocks
            .get(block_index)
            .ok_or(ReadError::CorruptedOffset("block_index out of bounds"))?;
        let end_logical = logical_offset
            .checked_add(len as u64)
            .ok_or(ReadError::CorruptedOffset("logical block read overflow"))?;
        if block.chunk_size == 0 || end_logical > block.total_bytes {
            return Err(ReadError::CorruptedOffset("logical block read out of bounds"));
        }

        let data = self.store.as_ref();
        let mut out = Vec::with_capacity(len);
        let mut remaining = len as u64;
        let mut chunk_idx = (logical_offset / block.chunk_size) as usize;
        let mut offset_in_chunk = logical_offset % block.chunk_size;

        while remaining > 0 {
            let chunk_file_off = *block
                .chunk_offsets
                .get(chunk_idx)
                .ok_or(ReadError::CorruptedOffset("chunk_idx out of bounds"))?;
            let to_read = remaining.min(block.chunk_size - offset_in_chunk);
            let phys_start = chunk_file_off.checked_add(offset_in_chunk)
                .and_then(|v| usize::try_from(v).ok()).ok_or(ReadError::CorruptedOffset("physical offset overflow"))?;
            let phys_end = phys_start.checked_add(to_read as usize)
                .ok_or(ReadError::CorruptedOffset("physical range overflow"))?;
            if phys_end > data.len() {
                return Err(ReadError::CorruptedOffset("physical chunk slice out of file"));
            }
            out.extend_from_slice(&data[phys_start..phys_end]);
            remaining -= to_read;
            chunk_idx += 1;
            offset_in_chunk = 0;
        }

        Ok(out)
    }

    /// Reads raw bytes of a `SingleElement` (or treats a 1-element/byte-array `Metadata_UserMetadata` entry uniformly).
    pub fn read_single_bytes(&self, entry: EntryType) -> Result<Option<Vec<u8>>, ReadError> {
        let ch = self.chapter(entry);
        match ch.format {
            EntryFormat::Undefined => Ok(None),
            EntryFormat::SingleElement => {
                let bytes =
                    self.read_block_range(ch.block_index as usize, ch.header_meta, ch.entries_meta as usize)?;
                Ok(Some(bytes))
            }
            EntryFormat::ConstantSizeElementArray => {
                let total = (ch.entries_meta as usize).saturating_mul(ch.header_meta as usize);
                let bytes = self.read_block_range(ch.block_index as usize, 0, total)?;
                Ok(Some(bytes))
            }
            EntryFormat::DynamicSizeElementArray => {
                if ch.dynamic_offsets.len() < 2 {
                    return Ok(Some(Vec::new()));
                }
                let start = ch.dynamic_offsets[0];
                let end = ch.dynamic_offsets[1];
                let bytes =
                    self.read_block_range(ch.block_index as usize, start, end.checked_sub(start).ok_or(ReadError::CorruptedOffset("reversed interval"))? as usize)?;
                Ok(Some(bytes))
            }
        }
    }

    pub fn read_single_u32(&self, entry: EntryType) -> Result<Option<u32>, ReadError> {
        let Some(bytes) = self.read_single_bytes(entry)? else {
            return Ok(None);
        };
        if bytes.len() < 4 {
            return Ok(None);
        }
        Ok(Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])))
    }

    pub fn read_single_i64(&self, entry: EntryType) -> Result<Option<i64>, ReadError> {
        let Some(bytes) = self.read_single_bytes(entry)? else {
            return Ok(None);
        };
        if bytes.len() < 8 {
            return Ok(None);
        }
        Ok(Some(i64::from_le_bytes(bytes[0..8].try_into().unwrap())))
    }

    fn read_const_raw(&self, entry: EntryType, expected_elem_size: usize) -> Result<Vec<u8>, ReadError> {
        let ch = self.chapter(entry);
        if ch.format != EntryFormat::ConstantSizeElementArray || ch.count() == 0 {
            return Ok(Vec::new());
        }
        let stride = ch.entries_meta as usize;
        if stride != expected_elem_size {
            return Err(ReadError::CorruptedOffset("unexpected constant element stride"));
        }
        let total = stride.saturating_mul(ch.count());
        self.read_block_range(ch.block_index as usize, 0, total)
    }

    pub fn read_u8_array(&self, entry: EntryType) -> Result<Vec<u8>, ReadError> {
        self.read_const_raw(entry, 1)
    }

    pub fn read_u16_array(&self, entry: EntryType) -> Result<Vec<u16>, ReadError> {
        let raw = self.read_const_raw(entry, 2)?;
        Ok(raw
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect())
    }

    pub fn read_i32_array(&self, entry: EntryType) -> Result<Vec<i32>, ReadError> {
        let raw = self.read_const_raw(entry, 4)?;
        Ok(raw
            .chunks_exact(4)
            .map(|c| i32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect())
    }

    pub fn read_u32_array(&self, entry: EntryType) -> Result<Vec<u32>, ReadError> {
        let raw = self.read_const_raw(entry, 4)?;
        Ok(raw
            .chunks_exact(4)
            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect())
    }

    pub fn read_i64_array(&self, entry: EntryType) -> Result<Vec<i64>, ReadError> {
        let raw = self.read_const_raw(entry, 8)?;
        Ok(raw
            .chunks_exact(8)
            .map(|c| i64::from_le_bytes(c.try_into().unwrap()))
            .collect())
    }

    pub fn read_u64_array(&self, entry: EntryType) -> Result<Vec<u64>, ReadError> {
        let raw = self.read_const_raw(entry, 8)?;
        Ok(raw
            .chunks_exact(8)
            .map(|c| u64::from_le_bytes(c.try_into().unwrap()))
            .collect())
    }

    /// Reads `InstanceId` / `Connections` / `SceneObjects_RootIds` as `i64`, seamlessly supporting `< v18` (`i32`) and `>= v18` (`u64` EntityId).
    pub fn read_entity_id_array(&self, entry: EntryType) -> Result<Vec<i64>, ReadError> {
        let ch = self.chapter(entry);
        if ch.format != EntryFormat::ConstantSizeElementArray || ch.count() == 0 {
            return Ok(Vec::new());
        }
        if ch.entries_meta == 8 {
            self.read_i64_array(entry)
        } else {
            Ok(self
                .read_i32_array(entry)?
                .into_iter()
                .map(|v| v as i64)
                .collect())
        }
    }

    /// Reads Unity 6 (`v19`) variable-width packed index chapters (`u16` / `u32` / `u64` with all-ones sentinel -> `None`).
    pub fn read_packed_index_array(&self, entry: EntryType) -> Result<Vec<Option<usize>>, ReadError> {
        let ch = self.chapter(entry);
        if ch.format != EntryFormat::ConstantSizeElementArray || ch.count() == 0 {
            return Ok(Vec::new());
        }
        match ch.entries_meta {
            2 => Ok(self
                .read_u16_array(entry)?
                .into_iter()
                .map(|v| (v != u16::MAX).then_some(v as usize))
                .collect()),
            4 => Ok(self
                .read_u32_array(entry)?
                .into_iter()
                .map(|v| (v != u32::MAX).then_some(v as usize))
                .collect()),
            8 => Ok(self
                .read_u64_array(entry)?
                .into_iter()
                .map(|v| (v != u64::MAX).then_some(v as usize))
                .collect()),
            _ => Err(ReadError::CorruptedOffset("unexpected packed index stride")),
        }
    }

    pub fn read_dynamic_bytes_array(&self, entry: EntryType) -> Result<Vec<Vec<u8>>, ReadError> {
        let ch = self.chapter(entry);
        if ch.format != EntryFormat::DynamicSizeElementArray || ch.count() == 0 {
            return Ok(Vec::new());
        }
        let n = ch.count();
        let base_off = ch.dynamic_offsets[0];
        let end_off = ch.dynamic_offsets[n];
        let all_bytes = self.read_block_range(
            ch.block_index as usize,
            base_off,
            (end_off.saturating_sub(base_off)) as usize,
        )?;
        let mut result = Vec::with_capacity(n);
        for i in 0..n {
            let Some(s_u64) = ch.dynamic_offsets[i].checked_sub(base_off) else {
                result.push(Vec::new());
                continue;
            };
            let Some(e_u64) = ch.dynamic_offsets[i + 1].checked_sub(base_off) else {
                result.push(Vec::new());
                continue;
            };
            let (s, e) = (s_u64 as usize, e_u64 as usize);
            if e >= s && e <= all_bytes.len() {
                result.push(all_bytes[s..e].to_vec());
            } else {
                result.push(Vec::new());
            }
        }
        Ok(result)
    }

    pub fn read_dynamic_element(&self, entry: EntryType, index: usize) -> Result<Vec<u8>, ReadError> {
        let ch = self.chapter(entry);
        if ch.format != EntryFormat::DynamicSizeElementArray || index >= ch.count() {
            return Ok(Vec::new());
        }
        let s = ch.dynamic_offsets[index];
        let e = ch.dynamic_offsets[index + 1];
        self.read_block_range(ch.block_index as usize, s, (e.saturating_sub(s)) as usize)
    }

    pub fn read_utf8_array(&self, entry: EntryType) -> Result<Vec<String>, ReadError> {
        let raw_items = self.read_dynamic_bytes_array(entry)?;
        Ok(raw_items
            .into_iter()
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .collect())
    }

    pub fn read_dynamic_i32_nested(&self, entry: EntryType) -> Result<Vec<Vec<i32>>, ReadError> {
        let raw_items = self.read_dynamic_bytes_array(entry)?;
        Ok(raw_items
            .into_iter()
            .map(|b| {
                b.chunks_exact(4)
                    .map(|c| i32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                    .collect()
            })
            .collect())
    }

    pub fn read_dynamic_u64_nested(&self, entry: EntryType) -> Result<Vec<Vec<u64>>, ReadError> {
        let raw_items = self.read_dynamic_bytes_array(entry)?;
        Ok(raw_items
            .into_iter()
            .map(|b| {
                b.chunks_exact(8)
                    .map(|c| u64::from_le_bytes(c.try_into().unwrap()))
                    .collect()
            })
            .collect())
    }
}

fn read_u16_at(data: &[u8], offset: usize) -> Option<u16> {
    let slice = data.get(offset..offset + 2)?;
    Cursor::new(slice).read_u16::<LittleEndian>().ok()
}

fn read_u32_at(data: &[u8], offset: usize) -> Option<u32> {
    let slice = data.get(offset..offset + 4)?;
    Cursor::new(slice).read_u32::<LittleEndian>().ok()
}

fn read_i32_at(data: &[u8], offset: usize) -> Option<i32> {
    let slice = data.get(offset..offset + 4)?;
    Cursor::new(slice).read_i32::<LittleEndian>().ok()
}

fn read_u64_at(data: &[u8], offset: usize) -> Option<u64> {
    let slice = data.get(offset..offset + 8)?;
    Cursor::new(slice).read_u64::<LittleEndian>().ok()
}

fn read_i64_at(data: &[u8], offset: usize) -> Option<i64> {
    let slice = data.get(offset..offset + 8)?;
    Cursor::new(slice).read_i64::<LittleEndian>().ok()
}

#[test]
fn checks_block_and_chunk_table_sizes_before_allocating() {
    let mut bytes = crate::build_synthetic_unity_snapshot(false);
    let dir = read_i64_at(&bytes, bytes.len() - 12).unwrap() as usize;
    let section = read_u64_at(&bytes, dir + 8).unwrap() as usize;
    let header = read_i64_at(&bytes, section + 8).unwrap() as usize;
    bytes[header + 8..header + 16].copy_from_slice(&u64::MAX.to_le_bytes());
    assert!(SnapshotReader::from_bytes(bytes.clone()).is_err());
    bytes[section + 4..section + 8].copy_from_slice(&i32::MAX.to_le_bytes());
    assert!(SnapshotReader::from_bytes(bytes).is_err());
}
