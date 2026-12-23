//! 纯 Rust ZIP 读取与流式解压（零额外依赖）：支持 Stored / Deflate（RFC 1951）、ZIP64、GBK 文件名，
//! 以及面向音频播放的 LRU 临时文件缓存（支持并发单飞、防路径穿越与防解压炸弹）。

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Result, anyhow, bail};
use parking_lot::Mutex;

use crate::audio::codec::crc32_update;

/// 文本/歌词/封面/CUE 条目最大解压字节数（16 MiB）
pub const MAX_SMALL_ENTRY_BYTES: u64 = 16 << 20;
/// 音频条目最大解压字节数（2 GiB，覆盖 24-bit 整轨 WAV/FLAC）
pub const MAX_AUDIO_ENTRY_BYTES: u64 = 2 << 30;
/// 导入阶段直接解压到内存读取标签的阈值（32 MiB）；超出此大小的 Deflate 条目在播放时补全标签
pub const IMPORT_MEM_TAG_LIMIT: u64 = 32 << 20;
/// 缓存目录容量上限（512 MiB）
const CACHE_MAX_BYTES: u64 = 512 << 20;

const SIG_LFH: u32 = 0x0403_4b50;
const SIG_CDH: u32 = 0x0201_4b50;
const SIG_EOCD: u32 = 0x0605_4b50;
const SIG_ZIP64_EOCD: u32 = 0x0606_4b50;
const SIG_ZIP64_LOC: u32 = 0x0706_4b50;

pub const METHOD_STORED: u16 = 0;
pub const METHOD_DEFLATE: u16 = 8;

/// ZIP 中央目录条目。
#[derive(Clone, Debug)]
pub struct ZipEntry {
    /// 规范化后的包内路径（统一使用 `/` 分隔，无前导 `/`）
    pub name: String,
    pub method: u16,
    pub flags: u16,
    pub crc32: u32,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub local_header_offset: u64,
}

impl ZipEntry {
    pub fn is_encrypted(&self) -> bool {
        self.flags & 0x0001 != 0
    }

    pub fn is_supported_method(&self) -> bool {
        matches!(self.method, METHOD_STORED | METHOD_DEFLATE)
    }
}

pub struct ZipArchive {
    file: File,
    entries: Vec<ZipEntry>,
}

impl ZipArchive {
    pub fn open(path: &Path) -> Result<Self> {
        let mut file = File::open(path)?;
        let entries = read_central_directory(&mut file)?;
        Ok(Self { file, entries })
    }

    pub fn entries(&self) -> &[ZipEntry] {
        &self.entries
    }

    pub fn find(&self, name: &str) -> Option<&ZipEntry> {
        let target = normalize_entry_name(name)?;
        self.entries.iter().find(|e| e.name == target)
    }

    /// 定位条目数据在 ZIP 文件中的起始偏移量。
    fn data_offset(&mut self, entry: &ZipEntry) -> Result<u64> {
        if entry.is_encrypted() {
            bail!("暂不支持加密的 ZIP 压缩包");
        }
        if !entry.is_supported_method() {
            bail!("不支持的 ZIP 压缩算法 ({})", entry.method);
        }
        self.file.seek(SeekFrom::Start(entry.local_header_offset))?;
        let mut hdr = [0u8; 30];
        self.file.read_exact(&mut hdr)?;
        if u32_le(&hdr, 0) != SIG_LFH {
            bail!("无效的 ZIP 本地文件头");
        }
        let name_len = u16_le(&hdr, 26) as u64;
        let extra_len = u16_le(&hdr, 28) as u64;
        entry
            .local_header_offset
            .checked_add(30)
            .and_then(|o| o.checked_add(name_len))
            .and_then(|o| o.checked_add(extra_len))
            .ok_or_else(|| anyhow!("ZIP 偏移量溢出"))
    }

    /// 为 Stored（未压缩）条目返回零拷贝随机读取切片，便于直接用 lofty 读标签。
    pub fn open_stored_slice(&mut self, entry: &ZipEntry) -> Result<SubFile> {
        if entry.method != METHOD_STORED {
            bail!("仅未压缩条目支持直接切片读取");
        }
        let start = self.data_offset(entry)?;
        let dup = self.file.try_clone()?;
        SubFile::new(dup, start, entry.uncompressed_size)
    }

    /// 将指定条目流式解压到 `writer`，边解压边校验大小上限与 CRC-32。
    pub fn extract_to<W: Write>(&mut self, entry: &ZipEntry, writer: &mut W, max_bytes: u64) -> Result<u64> {
        if entry.uncompressed_size > max_bytes {
            bail!("压缩包内文件过大（超过 {} MB 限制）", max_bytes >> 20);
        }
        let data_pos = self.data_offset(entry)?;
        self.file.seek(SeekFrom::Start(data_pos))?;
        let mut crc = !0u32;
        let written = match entry.method {
            METHOD_STORED => {
                let mut rem = entry.compressed_size.min(max_bytes);
                if entry.compressed_size > max_bytes {
                    bail!("压缩包内文件过大");
                }
                let mut buf = [0u8; 32 * 1024];
                let mut total = 0u64;
                while rem > 0 {
                    let want = (rem as usize).min(buf.len());
                    self.file.read_exact(&mut buf[..want])?;
                    writer.write_all(&buf[..want])?;
                    crc = crc32_update(crc, &buf[..want]);
                    rem -= want as u64;
                    total += want as u64;
                }
                total
            }
            METHOD_DEFLATE => {
                let mut limited = (&mut self.file).take(entry.compressed_size);
                let mut br = BufReader::with_capacity(32 * 1024, &mut limited);
                inflate_stream(&mut br, writer, max_bytes, &mut crc)?
            }
            m => bail!("不支持的 ZIP 压缩算法 ({m})"),
        };
        let actual_crc = !crc;
        if actual_crc != entry.crc32 {
            bail!("ZIP 文件 CRC 校验失败（压缩包可能已损坏）");
        }
        Ok(written)
    }

    /// 将指定条目解压到内存字节数组。
    pub fn read_bytes(&mut self, entry: &ZipEntry, max_bytes: u64) -> Result<Vec<u8>> {
        let cap = (entry.uncompressed_size as usize).min(max_bytes as usize).min(8 << 20);
        let mut out = Vec::with_capacity(cap);
        self.extract_to(entry, &mut out, max_bytes)?;
        Ok(out)
    }

    /// 按包内路径直接读取字节。
    pub fn read_entry_bytes(&mut self, name: &str, max_bytes: u64) -> Result<Vec<u8>> {
        let entry = self.find(name).ok_or_else(|| anyhow!("压缩包中找不到条目: {name}"))?.clone();
        self.read_bytes(&entry, max_bytes)
    }
}

/// 指向原文件某个连续区间的 `Read + Seek` 视图（用于零解压读取 Stored ZIP 条目）。
pub struct SubFile {
    file: File,
    start: u64,
    len: u64,
    pos: u64,
}

impl SubFile {
    fn new(mut file: File, start: u64, len: u64) -> Result<Self> {
        file.seek(SeekFrom::Start(start))?;
        Ok(Self { file, start, len, pos: 0 })
    }
}

impl Read for SubFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.len {
            return Ok(0);
        }
        let rem = (self.len - self.pos).min(buf.len() as u64) as usize;
        let n = self.file.read(&mut buf[..rem])?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for SubFile {
    fn seek(&mut self, style: SeekFrom) -> io::Result<u64> {
        let next = match style {
            SeekFrom::Start(n) => n as i128,
            SeekFrom::End(n) => self.len as i128 + n as i128,
            SeekFrom::Current(n) => self.pos as i128 + n as i128,
        };
        if next < 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "seek before start"));
        }
        let next = next as u64;
        self.file.seek(SeekFrom::Start(self.start.saturating_add(next)))?;
        self.pos = next;
        Ok(self.pos)
    }
}

// ---------- 包内路径工具 ----------

/// 规范化 ZIP 条目路径；忽略目录、macOS 元数据（`__MACOSX/`、`._*`）与路径穿越（`..`）。
pub fn normalize_entry_name(raw: &str) -> Option<String> {
    let s = raw.replace('\\', "/");
    if s.ends_with('/') {
        return None;
    }
    let mut parts = Vec::new();
    for seg in s.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." || seg.contains('\0') {
            return None;
        }
        parts.push(seg);
    }
    if parts.is_empty() {
        return None;
    }
    if parts[0].eq_ignore_ascii_case("__MACOSX") {
        return None;
    }
    if parts.last().is_some_and(|f| f.starts_with("._")) {
        return None;
    }
    Some(parts.join("/"))
}

pub fn entry_dir(entry: &str) -> &str {
    entry.rsplit_once('/').map_or("", |(d, _)| d)
}

pub fn entry_file_name(entry: &str) -> &str {
    entry.rsplit_once('/').map_or(entry, |(_, f)| f)
}

pub fn entry_stem(entry: &str) -> &str {
    let name = entry_file_name(entry);
    match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem,
        _ => name,
    }
}

pub fn entry_ext_lower(entry: &str) -> String {
    let name = entry_file_name(entry);
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => ext.to_ascii_lowercase(),
        _ => String::new(),
    }
}

/// 合成虚拟路径（仅用于文件名推断等只读展示，不直接用于文件系统访问）。
pub fn entry_as_path(entry: &str) -> &Path {
    Path::new(entry_file_name(entry))
}

/// 从条目所在目录推断专辑名（仅当条目处于子目录中时返回最内层目录名）。
pub fn entry_parent_folder(entry: &str) -> Option<&str> {
    let dir = entry_dir(entry);
    if dir.is_empty() { None } else { Some(dir.rsplit_once('/').map_or(dir, |(_, leaf)| leaf)) }
}

// ---------- ZIP 中央目录解析 ----------

fn u16_le(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}

fn u32_le(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

fn u64_le(b: &[u8], off: usize) -> u64 {
    u64::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3], b[off + 4], b[off + 5], b[off + 6], b[off + 7]])
}

fn decode_entry_name(raw: &[u8], utf8_flag: bool) -> String {
    if utf8_flag {
        return String::from_utf8_lossy(raw).into_owned();
    }
    if let Ok(s) = std::str::from_utf8(raw) {
        return s.to_owned();
    }
    let (s, _, _) = encoding_rs::GBK.decode(raw);
    s.into_owned()
}

fn read_central_directory(file: &mut File) -> Result<Vec<ZipEntry>> {
    let file_len = file.seek(SeekFrom::End(0))?;
    if file_len < 22 {
        bail!("不是有效的 ZIP 文件");
    }
    let search_len = file_len.min(65535 + 22) as usize;
    let search_start = file_len - search_len as u64;
    file.seek(SeekFrom::Start(search_start))?;
    let mut tail = vec![0u8; search_len];
    file.read_exact(&mut tail)?;

    // 从末尾向前查找 EOCD 签名，并验证注释长度恰好落到文件末尾
    let mut eocd_off = None;
    let mut i = tail.len() - 22;
    loop {
        if u32_le(&tail, i) == SIG_EOCD {
            let comment_len = u16_le(&tail, i + 20) as usize;
            if i + 22 + comment_len == tail.len() {
                eocd_off = Some(i);
                break;
            }
        }
        if i == 0 {
            break;
        }
        i -= 1;
    }
    let eocd_pos = eocd_off.ok_or_else(|| anyhow!("找不到 ZIP 中央目录结束标记"))?;
    let eocd_abs = search_start + eocd_pos as u64;
    let disk_no = u16_le(&tail, eocd_pos + 4);
    let cd_disk = u16_le(&tail, eocd_pos + 6);
    if disk_no != cd_disk && disk_no != 0xFFFF {
        bail!("暂不支持分卷 ZIP 压缩包");
    }

    let mut total_entries = u16_le(&tail, eocd_pos + 10) as u64;
    let mut cd_size = u32_le(&tail, eocd_pos + 12) as u64;
    let mut cd_offset = u32_le(&tail, eocd_pos + 16) as u64;

    // ZIP64 支持
    if (total_entries == 0xFFFF || cd_size == 0xFFFF_FFFF || cd_offset == 0xFFFF_FFFF) && eocd_abs >= 20 {
        file.seek(SeekFrom::Start(eocd_abs - 20))?;
        let mut loc = [0u8; 20];
        if file.read_exact(&mut loc).is_ok() && u32_le(&loc, 0) == SIG_ZIP64_LOC {
            let z64_off = u64_le(&loc, 8);
            if z64_off + 56 <= file_len {
                file.seek(SeekFrom::Start(z64_off))?;
                let mut z64 = [0u8; 56];
                file.read_exact(&mut z64)?;
                if u32_le(&z64, 0) == SIG_ZIP64_EOCD {
                    let z64_disk = u32_le(&z64, 16);
                    let z64_cd_disk = u32_le(&z64, 20);
                    if z64_disk != z64_cd_disk {
                        bail!("暂不支持分卷 ZIP 压缩包");
                    }
                    total_entries = u64_le(&z64, 32);
                    cd_size = u64_le(&z64, 40);
                    cd_offset = u64_le(&z64, 48);
                }
            }
        }
    }

    // 限制中央目录体积（64 MiB）避免畸形文件 OOM
    if cd_size > (64 << 20) || cd_offset.saturating_add(cd_size) > file_len {
        bail!("ZIP 中央目录范围无效");
    }
    file.seek(SeekFrom::Start(cd_offset))?;
    let mut cd = vec![0u8; cd_size as usize];
    file.read_exact(&mut cd)?;

    let mut entries = Vec::with_capacity((total_entries as usize).min(4096));
    let mut pos = 0usize;
    while pos + 46 <= cd.len() {
        if u32_le(&cd, pos) != SIG_CDH {
            break;
        }
        let flags = u16_le(&cd, pos + 8);
        let method = u16_le(&cd, pos + 10);
        let crc32 = u32_le(&cd, pos + 16);
        let mut comp_size = u32_le(&cd, pos + 20) as u64;
        let mut uncomp_size = u32_le(&cd, pos + 24) as u64;
        let name_len = u16_le(&cd, pos + 28) as usize;
        let extra_len = u16_le(&cd, pos + 30) as usize;
        let comment_len = u16_le(&cd, pos + 32) as usize;
        let mut lfh_off = u32_le(&cd, pos + 42) as u64;

        let end = pos + 46 + name_len + extra_len + comment_len;
        if end > cd.len() {
            break;
        }
        let name_bytes = &cd[pos + 46..pos + 46 + name_len];
        let extra = &cd[pos + 46 + name_len..pos + 46 + name_len + extra_len];

        // ZIP64 extra field (0x0001)
        if uncomp_size == 0xFFFF_FFFF || comp_size == 0xFFFF_FFFF || lfh_off == 0xFFFF_FFFF {
            parse_zip64_extra(extra, &mut uncomp_size, &mut comp_size, &mut lfh_off);
        }

        let decoded = decode_entry_name(name_bytes, flags & 0x0800 != 0);
        if let Some(name) = normalize_entry_name(&decoded) {
            entries.push(ZipEntry {
                name,
                method,
                flags,
                crc32,
                compressed_size: comp_size,
                uncompressed_size: uncomp_size,
                local_header_offset: lfh_off,
            });
        }
        pos = end;
    }
    Ok(entries)
}

fn parse_zip64_extra(extra: &[u8], uncomp: &mut u64, comp: &mut u64, lfh_off: &mut u64) {
    let mut p = 0usize;
    while p + 4 <= extra.len() {
        let id = u16_le(extra, p);
        let sz = u16_le(extra, p + 2) as usize;
        p += 4;
        if p + sz > extra.len() {
            break;
        }
        if id == 0x0001 {
            let mut q = p;
            if *uncomp == 0xFFFF_FFFF && q + 8 <= p + sz {
                *uncomp = u64_le(extra, q);
                q += 8;
            }
            if *comp == 0xFFFF_FFFF && q + 8 <= p + sz {
                *comp = u64_le(extra, q);
                q += 8;
            }
            if *lfh_off == 0xFFFF_FFFF && q + 8 <= p + sz {
                *lfh_off = u64_le(extra, q);
            }
            return;
        }
        p += sz;
    }
}

// ---------- RFC 1951 Raw Inflate（纯 Rust 流式实现） ----------

const WIN_SIZE: usize = 32768;
const WIN_MASK: usize = WIN_SIZE - 1;
const FAST_BITS: usize = 9;
const FAST_SIZE: usize = 1 << FAST_BITS;
const FAST_MASK: u32 = (FAST_SIZE - 1) as u32;

const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258,
];
const LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385,
    24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13,
];
const CLEN_ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

struct BitReader<R> {
    inner: R,
    buf: u64,
    bits: u32,
    eof: bool,
}

impl<R: Read> BitReader<R> {
    fn new(inner: R) -> Self {
        Self { inner, buf: 0, bits: 0, eof: false }
    }

    #[inline]
    fn fill(&mut self) -> Result<()> {
        if self.eof || self.bits >= 56 {
            return Ok(());
        }
        let mut tmp = [0u8; 8];
        let want = ((64 - self.bits) / 8) as usize;
        let mut got = 0;
        while got < want {
            match self.inner.read(&mut tmp[got..want])? {
                0 => {
                    self.eof = true;
                    break;
                }
                n => got += n,
            }
        }
        for &b in &tmp[..got] {
            self.buf |= (b as u64) << self.bits;
            self.bits += 8;
        }
        Ok(())
    }

    #[inline]
    fn peek_bits(&mut self, n: u32) -> Result<u32> {
        if self.bits < n {
            self.fill()?;
        }
        Ok((self.buf & ((1u64 << n) - 1)) as u32)
    }

    #[inline]
    fn consume(&mut self, n: u32) -> Result<()> {
        if self.bits < n {
            bail!("Deflate 流意外截断");
        }
        self.buf >>= n;
        self.bits -= n;
        Ok(())
    }

    #[inline]
    fn read_bits(&mut self, n: u32) -> Result<u32> {
        if n == 0 {
            return Ok(0);
        }
        if self.bits < n {
            self.fill()?;
            if self.bits < n {
                bail!("Deflate 流意外截断");
            }
        }
        let v = (self.buf & ((1u64 << n) - 1)) as u32;
        self.buf >>= n;
        self.bits -= n;
        Ok(v)
    }

    fn align_byte(&mut self) {
        let drop = self.bits & 7;
        self.buf >>= drop;
        self.bits -= drop;
    }

    fn read_exact_aligned(&mut self, out: &mut [u8]) -> Result<()> {
        let mut i = 0;
        while i < out.len() && self.bits >= 8 {
            out[i] = (self.buf & 0xFF) as u8;
            self.buf >>= 8;
            self.bits -= 8;
            i += 1;
        }
        if i < out.len() {
            self.inner.read_exact(&mut out[i..])?;
        }
        Ok(())
    }
}

struct Huffman {
    /// 9-bit 快速查表：高 12 位为 symbol，低 4 位为 bit len（0 表示需走慢路径）
    fast: [u16; FAST_SIZE],
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Huffman {
    fn build(lengths: &[u8]) -> Result<Self> {
        let mut counts = [0u16; 16];
        for &l in lengths {
            if l > 15 {
                bail!("无效的 Huffman 码长");
            }
            if l > 0 {
                counts[l as usize] += 1;
            }
        }

        let mut left = 1i32;
        for len in 1..=15 {
            left = (left << 1) - counts[len] as i32;
            if left < 0 {
                bail!("过满的 Huffman 码表");
            }
        }

        let mut offsets = [0u16; 16];
        let mut total = 0u16;
        for len in 1..=15 {
            offsets[len] = total;
            total += counts[len];
        }
        let mut symbols = vec![0u16; total as usize];
        let mut next = offsets;
        for (sym, &l) in lengths.iter().enumerate() {
            if l > 0 {
                let idx = next[l as usize] as usize;
                symbols[idx] = sym as u16;
                next[l as usize] += 1;
            }
        }

        let mut fast = [0u16; FAST_SIZE];
        let mut code = 0u32;
        for len in 1..=FAST_BITS {
            let cnt = counts[len] as usize;
            let start = offsets[len] as usize;
            for &sym in &symbols[start..start + cnt] {
                let rev = reverse_bits(code, len as u32) as usize;
                let entry = (sym << 4) | (len as u16);
                let step = 1usize << len;
                let mut idx = rev;
                while idx < FAST_SIZE {
                    fast[idx] = entry;
                    idx += step;
                }
                code += 1;
            }
            code <<= 1;
        }

        Ok(Self { fast, counts, symbols })
    }

    #[inline]
    fn decode<R: Read>(&self, br: &mut BitReader<R>) -> Result<u16> {
        let peek = br.peek_bits(FAST_BITS as u32)? & FAST_MASK;
        let entry = self.fast[peek as usize];
        if entry != 0 {
            let len = (entry & 0x0F) as u32;
            br.consume(len)?;
            return Ok(entry >> 4);
        }
        // 慢路径：canonical Huffman 逐位解码（码长 10..=15）
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0usize;
        for len in 1..=15 {
            code |= br.read_bits(1)? as i32;
            let count = self.counts[len] as i32;
            if code - count < first {
                return Ok(self.symbols[index + (code - first) as usize]);
            }
            index += count as usize;
            first = (first + count) << 1;
            code <<= 1;
        }
        bail!("无效的 Huffman 编码")
    }
}

#[inline]
fn reverse_bits(mut v: u32, len: u32) -> u32 {
    let mut r = 0u32;
    for _ in 0..len {
        r = (r << 1) | (v & 1);
        v >>= 1;
    }
    r
}

fn fixed_tables() -> (&'static Huffman, &'static Huffman) {
    static FIXED: OnceLock<(Huffman, Huffman)> = OnceLock::new();
    let (lit, dist) = FIXED.get_or_init(|| {
        let mut lit_len = [0u8; 288];
        lit_len[..=143].fill(8);
        lit_len[144..=255].fill(9);
        lit_len[256..=279].fill(7);
        lit_len[280..=287].fill(8);
        let dist_len = [5u8; 32];
        (Huffman::build(&lit_len).unwrap(), Huffman::build(&dist_len).unwrap())
    });
    (lit, dist)
}

struct Window<'a, W: Write> {
    buf: Vec<u8>,
    pos: usize,
    total: u64,
    max_bytes: u64,
    crc: &'a mut u32,
    out: &'a mut W,
}

impl<'a, W: Write> Window<'a, W> {
    fn new(out: &'a mut W, max_bytes: u64, crc: &'a mut u32) -> Self {
        Self { buf: vec![0u8; WIN_SIZE], pos: 0, total: 0, max_bytes, crc, out }
    }

    fn flush_window(&mut self) -> Result<()> {
        if self.pos > 0 {
            let slice = &self.buf[..self.pos];
            self.out.write_all(slice)?;
            *self.crc = crc32_update(*self.crc, slice);
            self.pos = 0;
        }
        Ok(())
    }

    #[inline]
    fn push_byte(&mut self, b: u8) -> Result<()> {
        if self.total >= self.max_bytes {
            bail!("解压体积超出安全上限");
        }
        self.buf[self.pos] = b;
        self.pos += 1;
        self.total += 1;
        if self.pos == WIN_SIZE {
            self.flush_window()?;
        }
        Ok(())
    }

    fn push_slice(&mut self, mut data: &[u8]) -> Result<()> {
        if self.total.saturating_add(data.len() as u64) > self.max_bytes {
            bail!("解压体积超出安全上限");
        }
        while !data.is_empty() {
            let room = WIN_SIZE - self.pos;
            let take = room.min(data.len());
            self.buf[self.pos..self.pos + take].copy_from_slice(&data[..take]);
            self.pos += take;
            self.total += take as u64;
            data = &data[take..];
            if self.pos == WIN_SIZE {
                self.flush_window()?;
            }
        }
        Ok(())
    }

    fn copy_match(&mut self, dist: usize, len: usize) -> Result<()> {
        if dist == 0 || dist as u64 > self.total || dist > WIN_SIZE {
            bail!("无效的 Deflate 回溯距离");
        }
        if self.total.saturating_add(len as u64) > self.max_bytes {
            bail!("解压体积超出安全上限");
        }
        let mut src = (self.pos + WIN_SIZE - dist) & WIN_MASK;
        for _ in 0..len {
            let b = self.buf[src];
            src = (src + 1) & WIN_MASK;
            self.buf[self.pos] = b;
            self.pos += 1;
            self.total += 1;
            if self.pos == WIN_SIZE {
                self.flush_window()?;
            }
        }
        Ok(())
    }
}

fn inflate_stream<R: Read, W: Write>(reader: R, writer: &mut W, max_bytes: u64, crc: &mut u32) -> Result<u64> {
    let mut br = BitReader::new(reader);
    let mut win = Window::new(writer, max_bytes, crc);
    let mut raw_buf = [0u8; 4096];

    loop {
        let bfinal = br.read_bits(1)?;
        let btype = br.read_bits(2)?;
        match btype {
            0 => {
                br.align_byte();
                let mut hdr = [0u8; 4];
                br.read_exact_aligned(&mut hdr)?;
                let len = u16::from_le_bytes([hdr[0], hdr[1]]);
                let nlen = u16::from_le_bytes([hdr[2], hdr[3]]);
                if len != !nlen {
                    bail!("Deflate 非压缩块长度校验失败");
                }
                let mut rem = len as usize;
                while rem > 0 {
                    let take = rem.min(raw_buf.len());
                    br.read_exact_aligned(&mut raw_buf[..take])?;
                    win.push_slice(&raw_buf[..take])?;
                    rem -= take;
                }
            }
            1 => {
                let (lit, dist) = fixed_tables();
                decode_huffman_block(&mut br, &mut win, lit, dist)?;
            }
            2 => {
                let (lit, dist) = read_dynamic_tables(&mut br)?;
                decode_huffman_block(&mut br, &mut win, &lit, &dist)?;
            }
            _ => bail!("无效的 Deflate 块类型"),
        }
        if bfinal != 0 {
            break;
        }
    }
    win.flush_window()?;
    Ok(win.total)
}

fn read_dynamic_tables<R: Read>(br: &mut BitReader<R>) -> Result<(Huffman, Huffman)> {
    let hlit = br.read_bits(5)? as usize + 257;
    let hdist = br.read_bits(5)? as usize + 1;
    let hclen = br.read_bits(4)? as usize + 4;
    if hlit > 286 || hdist > 30 {
        bail!("动态 Huffman 表尺寸超限");
    }

    let mut clen_lens = [0u8; 19];
    for &idx in &CLEN_ORDER[..hclen] {
        clen_lens[idx] = br.read_bits(3)? as u8;
    }
    let clen_tree = Huffman::build(&clen_lens)?;

    let total = hlit + hdist;
    let mut lengths = vec![0u8; total];
    let mut i = 0usize;
    while i < total {
        let sym = clen_tree.decode(br)?;
        match sym {
            0..=15 => {
                lengths[i] = sym as u8;
                i += 1;
            }
            16 => {
                if i == 0 {
                    bail!("动态 Huffman 重复码缺少前导值");
                }
                let rep = br.read_bits(2)? as usize + 3;
                if i + rep > total {
                    bail!("动态 Huffman 码长溢出");
                }
                let prev = lengths[i - 1];
                lengths[i..i + rep].fill(prev);
                i += rep;
            }
            17 => {
                let rep = br.read_bits(3)? as usize + 3;
                if i + rep > total {
                    bail!("动态 Huffman 码长溢出");
                }
                i += rep;
            }
            18 => {
                let rep = br.read_bits(7)? as usize + 11;
                if i + rep > total {
                    bail!("动态 Huffman 码长溢出");
                }
                i += rep;
            }
            _ => bail!("无效的动态 Huffman 码长符号"),
        }
    }

    if lengths[256] == 0 {
        bail!("动态 Huffman 缺少块结束符号 256");
    }
    let lit = Huffman::build(&lengths[..hlit])?;
    let dist = Huffman::build(&lengths[hlit..])?;
    Ok((lit, dist))
}

fn decode_huffman_block<R: Read, W: Write>(br: &mut BitReader<R>, win: &mut Window<'_, W>, lit: &Huffman, dist: &Huffman) -> Result<()> {
    loop {
        let sym = lit.decode(br)?;
        if sym < 256 {
            win.push_byte(sym as u8)?;
        } else if sym == 256 {
            return Ok(());
        } else {
            let li = (sym - 257) as usize;
            if li >= LEN_BASE.len() {
                bail!("无效的长度符号 {sym}");
            }
            let length = LEN_BASE[li] as usize + br.read_bits(LEN_EXTRA[li] as u32)? as usize;
            let di = dist.decode(br)? as usize;
            if di >= DIST_BASE.len() {
                bail!("无效的距离符号 {di}");
            }
            let distance = DIST_BASE[di] as usize + br.read_bits(DIST_EXTRA[di] as u32)? as usize;
            win.copy_match(distance, length)?;
        }
    }
}

// ---------- LRU 临时缓存管理 ----------

struct CacheItem {
    path: PathBuf,
    size: u64,
    last_used: u64,
}

#[derive(Default)]
struct CacheState {
    items: HashMap<String, CacheItem>,
    locks: HashMap<String, Arc<Mutex<()>>>,
    tick: u64,
}

fn cache_state() -> &'static Mutex<CacheState> {
    static STATE: OnceLock<Mutex<CacheState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(CacheState::default()))
}

fn cache_root_dir() -> PathBuf {
    std::env::temp_dir().join("AirPlay3").join("zip-cache")
}

fn session_cache_dir() -> PathBuf {
    cache_root_dir().join(format!("p{}", std::process::id()))
}

/// 启动时清理上次异常退出残留的旧进程缓存目录。
pub fn cleanup_stale_cache() {
    let root = cache_root_dir();
    let Ok(rd) = fs::read_dir(&root) else { return };
    let self_name = format!("p{}", std::process::id());
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name == self_name {
            continue;
        }
        // 只删除以 p<digits> 命名的会话缓存目录，如果里面有文件被其他运行中实例锁定会自动跳过
        if name.starts_with('p') && name[1..].chars().all(|c| c.is_ascii_digit()) {
            let _ = fs::remove_dir_all(e.path());
        }
    }
}

/// 退出时清理当前进程解压的临时音频缓存。
pub fn cleanup_session_cache() {
    let _ = fs::remove_dir_all(session_cache_dir());
    let mut st = cache_state().lock();
    st.items.clear();
}

fn fnv1a_128(parts: &[&[u8]]) -> u128 {
    const OFFSET: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;
    let mut h = OFFSET;
    for part in parts {
        for &b in *part {
            h ^= b as u128;
            h = h.wrapping_mul(PRIME);
        }
        h ^= 0xFF;
        h = h.wrapping_mul(PRIME);
    }
    h
}

fn cache_key(zip_path: &Path, entry: &str) -> Result<String> {
    let meta = fs::metadata(zip_path)?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    let canon = fs::canonicalize(zip_path).unwrap_or_else(|_| zip_path.to_path_buf());
    let h = fnv1a_128(&[
        canon.to_string_lossy().to_lowercase().as_bytes(),
        &meta.len().to_le_bytes(),
        &mtime.to_le_bytes(),
        entry.as_bytes(),
    ]);
    Ok(format!("{h:032x}"))
}

/// 如果条目已解压到缓存，直接返回缓存路径（不触发解压）。
pub fn cached_path(zip_path: &Path, entry: &str) -> Option<PathBuf> {
    let norm = normalize_entry_name(entry)?;
    let key = cache_key(zip_path, &norm).ok()?;
    let mut st = cache_state().lock();
    st.tick += 1;
    let tick = st.tick;
    if let Some(item) = st.items.get_mut(&key) {
        if item.path.is_file() {
            item.last_used = tick;
            return Some(item.path.clone());
        }
    }
    None
}

/// 确保 ZIP 中的指定音频条目已解压到本地临时缓存文件，返回缓存文件路径。
pub fn materialize(zip_path: &Path, entry: &str) -> Result<PathBuf> {
    let norm = normalize_entry_name(entry).ok_or_else(|| anyhow!("无效的压缩包条目路径"))?;
    let key = cache_key(zip_path, &norm)?;

    let key_lock = {
        let mut st = cache_state().lock();
        st.tick += 1;
        let tick = st.tick;
        if let Some(item) = st.items.get_mut(&key) {
            if item.path.is_file() {
                item.last_used = tick;
                return Ok(item.path.clone());
            }
        }
        st.locks.entry(key.clone()).or_insert_with(|| Arc::new(Mutex::new(()))).clone()
    };

    let _guard = key_lock.lock();

    // 拿到单飞锁后再检查一次，避免并发重复解压
    {
        let mut st = cache_state().lock();
        st.tick += 1;
        let tick = st.tick;
        if let Some(item) = st.items.get_mut(&key) {
            if item.path.is_file() {
                item.last_used = tick;
                return Ok(item.path.clone());
            }
        }
    }

    let dir = session_cache_dir();
    fs::create_dir_all(&dir)?;

    let ext = entry_ext_lower(&norm);
    let safe_ext: String = ext.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '+').take(8).collect();
    let dst = if safe_ext.is_empty() { dir.join(&key) } else { dir.join(format!("{key}.{safe_ext}")) };
    let tmp = dir.join(format!("{key}.{}.tmp", SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos())));

    let mut archive = ZipArchive::open(zip_path)?;
    let ze = archive.find(&norm).ok_or_else(|| anyhow!("压缩包中找不到文件: {norm}"))?.clone();
    let written = (|| -> Result<u64> {
        let f = File::create(&tmp)?;
        let mut w = BufWriter::with_capacity(64 * 1024, f);
        let n = archive.extract_to(&ze, &mut w, MAX_AUDIO_ENTRY_BYTES)?;
        w.flush()?;
        Ok(n)
    })();

    let size = match written {
        Ok(n) => {
            if dst.exists() {
                let _ = fs::remove_file(&dst);
            }
            if let Err(e) = fs::rename(&tmp, &dst) {
                let _ = fs::remove_file(&tmp);
                return Err(e.into());
            }
            n
        }
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
    };

    {
        let mut st = cache_state().lock();
        st.tick += 1;
        let tick = st.tick;
        st.items.insert(key.clone(), CacheItem { path: dst.clone(), size, last_used: tick });
        evict_lru(&mut st, &key);
    }

    Ok(dst)
}

fn evict_lru(st: &mut CacheState, keep_key: &str) {
    let mut total: u64 = st.items.values().map(|i| i.size).sum();
    if total <= CACHE_MAX_BYTES {
        return;
    }
    let mut order: Vec<(u64, String)> = st
        .items
        .iter()
        .filter(|(k, _)| k.as_str() != keep_key)
        .map(|(k, v)| (v.last_used, k.clone()))
        .collect();
    order.sort_by_key(|(t, _)| *t);
    for (_, k) in order {
        if total <= CACHE_MAX_BYTES {
            break;
        }
        if let Some(item) = st.items.get(&k) {
            // Windows 上正在播放的文件会被解码器持有句柄，remove_file 返回 Err，自然跳过
            if fs::remove_file(&item.path).is_ok() || !item.path.exists() {
                total = total.saturating_sub(item.size);
                st.items.remove(&k);
                st.locks.remove(&k);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 构造一个最简合法 Stored ZIP（供单元测试用）。
    fn build_stored_zip(entries: &[(&[u8], &[u8], bool)]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cd = Vec::new();
        for &(name, data, utf8) in entries {
            let lfh_off = out.len() as u32;
            let crc = crate::audio::codec::crc32(data);
            let flags: u16 = if utf8 { 0x0800 } else { 0 };
            // Local file header
            out.extend_from_slice(&SIG_LFH.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes()); // version needed
            out.extend_from_slice(&flags.to_le_bytes());
            out.extend_from_slice(&METHOD_STORED.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes()); // time/date
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // extra len
            out.extend_from_slice(name);
            out.extend_from_slice(data);

            // Central directory header
            cd.extend_from_slice(&SIG_CDH.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes()); // version made by
            cd.extend_from_slice(&20u16.to_le_bytes()); // version needed
            cd.extend_from_slice(&flags.to_le_bytes());
            cd.extend_from_slice(&METHOD_STORED.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&crc.to_le_bytes());
            cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(name.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes()); // extra
            cd.extend_from_slice(&0u16.to_le_bytes()); // comment
            cd.extend_from_slice(&0u16.to_le_bytes()); // disk
            cd.extend_from_slice(&0u16.to_le_bytes()); // internal attr
            cd.extend_from_slice(&0u32.to_le_bytes()); // external attr
            cd.extend_from_slice(&lfh_off.to_le_bytes());
            cd.extend_from_slice(name);
        }
        let cd_off = out.len() as u32;
        let cd_len = cd.len() as u32;
        out.extend_from_slice(&cd);
        // EOCD
        out.extend_from_slice(&SIG_EOCD.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_len.to_le_bytes());
        out.extend_from_slice(&cd_off.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn inflate_fixed_and_uncompressed() {
        // 1. BFINAL=1, BTYPE=00 (uncompressed), LEN=5, NLEN=!5, "hello"
        let raw = [0x01u8, 0x05, 0x00, 0xFA, 0xFF, b'h', b'e', b'l', b'l', b'o'];
        let mut out = Vec::new();
        let mut crc = !0u32;
        let n = inflate_stream(&raw[..], &mut out, 1024, &mut crc).unwrap();
        assert_eq!(n, 5);
        assert_eq!(out, b"hello");
        assert_eq!(!crc, crate::audio::codec::crc32(b"hello"));

        // 2. Fixed Huffman: "Hello, Hello, Hello!"（标准 RFC 1951 raw deflate，含 LZ77 匹配）
        let deflated = [0xf3, 0x48, 0xcd, 0xc9, 0xc9, 0xd7, 0x51, 0xf0, 0x40, 0xa2, 0x14, 0x01];
        let mut out = Vec::new();
        let mut crc = !0u32;
        let n = inflate_stream(&deflated[..], &mut out, 1024, &mut crc).unwrap();
        assert_eq!(n, 20);
        assert_eq!(out, b"Hello, Hello, Hello!");
        assert_eq!(!crc, crate::audio::codec::crc32(b"Hello, Hello, Hello!"));
    }

    #[test]
    fn stored_zip_gbk_and_security() {
        let dir = std::env::temp_dir().join(format!("ap3_zip_test_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let zip_path = dir.join("album.zip");
        let (gbk_name, _, _) = encoding_rs::GBK.encode("专辑/01 - 晴天.lrc");
        let lrc_body = "[00:01.00]故事的小黄花".as_bytes();
        let bytes = build_stored_zip(&[
            (&gbk_name, lrc_body, false),
            (b"../evil.mp3", b"bad", true),
            (b"__MACOSX/._01.mp3", b"mac", true),
            (b"folder/._hidden.mp3", b"mac", true),
            (b"folder/", b"", true),
        ]);
        fs::write(&zip_path, bytes).unwrap();

        let mut z = ZipArchive::open(&zip_path).unwrap();
        assert_eq!(z.entries().len(), 1);
        assert_eq!(z.entries()[0].name, "专辑/01 - 晴天.lrc");
        let got = z.read_entry_bytes("专辑/01 - 晴天.lrc", MAX_SMALL_ENTRY_BYTES).unwrap();
        assert_eq!(got, lrc_body);

        // SubFile 零拷贝切片读
        let entry = z.entries()[0].clone();
        let mut sub = z.open_stored_slice(&entry).unwrap();
        let mut s = Vec::new();
        sub.read_to_end(&mut s).unwrap();
        assert_eq!(s, lrc_body);
        sub.seek(SeekFrom::End(-3)).unwrap();
        let mut tail = [0u8; 3];
        sub.read_exact(&mut tail).unwrap();
        assert_eq!(&tail, &lrc_body[lrc_body.len() - 3..]);

        // materialize 缓存
        let p1 = materialize(&zip_path, "专辑/01 - 晴天.lrc").unwrap();
        let p2 = materialize(&zip_path, "专辑/01 - 晴天.lrc").unwrap();
        assert_eq!(p1, p2);
        assert_eq!(fs::read(&p1).unwrap(), lrc_body);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn real_deflate_zip_via_powershell() {
        // 用 Windows 自带 PowerShell System.IO.Compression 生成真实 Deflate（含动态 Huffman + 跨 32KB 窗口）ZIP
        let dir = std::env::temp_dir().join(format!("ap3_zip_ps_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src").join("CD1")).unwrap();
        // 生成 > 80 KB 既有重复又有伪随机的数据，强制触发 Dynamic Huffman 和跨 32KB 窗口
        let mut big = Vec::with_capacity(90_000);
        let mut seed = 0x1234_5678u32;
        for i in 0..90_000usize {
            if (i / 200) % 3 == 0 {
                big.push(b"AirPlay3-Deflate-Test-Pattern-0123456789!"[i % 41]);
            } else {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                big.push((seed >> 24) as u8);
            }
        }
        let lrc = "[00:00.50]测试歌词第一行\n[00:05.00]测试歌词第二行\n".as_bytes();
        fs::write(dir.join("src").join("CD1").join("big.bin"), &big).unwrap();
        fs::write(dir.join("src").join("CD1").join("song.lrc"), lrc).unwrap();

        let zip_path = dir.join("real.zip");
        let cmd = format!(
            "Compress-Archive -Path '{}' -DestinationPath '{}' -Force",
            dir.join("src").join("*").display(),
            zip_path.display()
        );
        let ok = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", &cmd])
            .status()
            .is_ok_and(|s| s.success());
        if ok && zip_path.is_file() {
            let mut z = ZipArchive::open(&zip_path).unwrap();
            assert_eq!(z.entries().len(), 2);
            let got_big = z.read_entry_bytes("CD1/big.bin", MAX_SMALL_ENTRY_BYTES).unwrap();
            assert_eq!(got_big, big);
            let got_lrc = z.read_entry_bytes("CD1/song.lrc", MAX_SMALL_ENTRY_BYTES).unwrap();
            assert_eq!(got_lrc, lrc);

            // 超限保护
            assert!(z.read_entry_bytes("CD1/big.bin", 1024).is_err());
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
