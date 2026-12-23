//! 歌词：LRC 解析、本地查找、在线下载（LRCLIB，替代已停止服务的 lyric.airplayme.com）。

pub mod find;
pub mod lrc;
pub mod lrclib;
pub mod online;
pub mod query;

use std::path::{Path, PathBuf};

pub use lrc::{Line, Lyrics};

#[derive(Clone, Debug, PartialEq)]
pub enum LyricSource {
    File(PathBuf),
    Archive(PathBuf, String),
    Embedded,
}

pub struct LyricRequest<'a> {
    /// 真实磁盘上的音频文件（ZIP 曲目已解压到缓存时指向缓存文件；否则为普通音频路径）
    pub audio: &'a Path,
    /// 若来自 ZIP 压缩包：`(zip_path, audio_entry)`
    pub archive: Option<(&'a Path, &'a str)>,
    pub is_cue: bool,
    pub title: &'a str,
    pub artist: &'a str,
    /// 用户手动关联的歌词文件
    pub linked: Option<&'a Path>,
    /// 用户选择了"取消歌词关联"
    pub unlinked: bool,
    pub search_dirs: &'a [PathBuf],
}

pub fn read_lrc_file(path: &Path) -> Option<Lyrics> {
    let bytes = std::fs::read(path).ok()?;
    Some(lrc::parse(&crate::util::text::decode_text(&bytes)))
}

/// 按优先级加载：手动关联 > 内嵌(带时间轴) > 压缩包内/本地 .lrc > 内嵌纯文本。
pub fn load(req: &LyricRequest) -> Option<(Lyrics, LyricSource)> {
    if req.unlinked {
        return None;
    }
    if let Some(p) = req.linked {
        if let Some(l) = read_lrc_file(p) {
            return Some((l, LyricSource::File(p.to_path_buf())));
        }
    }
    let embedded = if req.is_cue || !req.audio.is_file() {
        None
    } else {
        crate::media::metadata::read_embedded_lyrics(req.audio).map(|t| lrc::parse(&t))
    };
    if embedded.as_ref().is_some_and(|l| l.has_singing_lines()) {
        return embedded.map(|l| (l, LyricSource::Embedded));
    }
    if let Some((zip_path, audio_entry)) = req.archive {
        if let Some((entry, bytes)) = find::find_lrc_in_zip(zip_path, audio_entry, req.is_cue, req.title, req.artist) {
            let l = lrc::parse(&crate::util::text::decode_text(&bytes));
            if !l.lines.is_empty() {
                return Some((l, LyricSource::Archive(zip_path.to_path_buf(), entry)));
            }
        }
        if let Some(p) = find::find_lrc_in_dirs(req.search_dirs, req.title, req.artist) {
            if let Some(l) = read_lrc_file(&p).filter(|l| !l.lines.is_empty()) {
                return Some((l, LyricSource::File(p)));
            }
        }
    } else {
        let q = find::LrcQuery { audio: req.audio, is_cue: req.is_cue, title: req.title, artist: req.artist, dirs: req.search_dirs };
        if let Some(p) = find::find_lrc(&q) {
            if let Some(l) = read_lrc_file(&p).filter(|l| !l.lines.is_empty()) {
                return Some((l, LyricSource::File(p)));
            }
        }
    }
    embedded.filter(|l| !l.lines.is_empty()).map(|l| (l, LyricSource::Embedded))
}
