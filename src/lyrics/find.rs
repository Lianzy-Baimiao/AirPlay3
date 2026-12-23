//! 在本地查找与曲目对应的 .lrc 文件。
//!
//! 查找顺序：同目录同名 → `艺人 - 曲目.lrc`（自定义目录、程序歌词目录、同目录）→ 同目录模糊匹配。
//! 模糊匹配解决 `七月七日晴.lrc` 对应 `许慧欣 - 七月七日晴.flac` 这类文件名不一致的情况。

use std::path::{Path, PathBuf};

use crate::util::sanitize_file_name;
use crate::util::text::{base_title, normalize_match_key};

pub struct LrcQuery<'a> {
    pub audio: &'a Path,
    /// CUE 分轨共用一个音频文件，不能按音频文件名匹配
    pub is_cue: bool,
    pub title: &'a str,
    pub artist: &'a str,
    pub dirs: &'a [PathBuf],
}

/// 同目录模糊匹配时最多检查的 .lrc 数量（防止超大目录拖慢）
const MAX_SCAN: usize = 4000;

pub fn find_lrc(q: &LrcQuery) -> Option<PathBuf> {
    let dir = q.audio.parent()?;
    if !q.is_cue {
        for ext in ["lrc", "yrc"] {
            let same = q.audio.with_extension(ext);
            if same.is_file() {
                return Some(same);
            }
        }
    }
    let names = candidate_names(q.title, q.artist);
    for d in q.dirs.iter().map(PathBuf::as_path).chain(std::iter::once(dir)) {
        for n in &names {
            for ext in ["lrc", "yrc"] {
                let p = d.join(n).with_extension(ext);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    fuzzy_in_dir(dir, q)
}

/// 仅在指定搜索目录列表（不含音频所在目录）中按 `艺人 - 曲目` / `曲目` 查找 .lrc / .yrc。
pub fn find_lrc_in_dirs(dirs: &[PathBuf], title: &str, artist: &str) -> Option<PathBuf> {
    let names = candidate_names(title, artist);
    for d in dirs {
        for n in &names {
            for ext in ["lrc", "yrc"] {
                let p = d.join(n).with_extension(ext);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    None
}

/// 在 ZIP 压缩包中查找与指定音频条目对应的 .lrc / .yrc（优先同目录，其次包内其他目录如 `Lyrics/`）。
pub fn find_lrc_in_zip(zip_path: &Path, audio_entry: &str, is_cue: bool, title: &str, artist: &str) -> Option<(String, Vec<u8>)> {
    use crate::media::zip::{self, MAX_SMALL_ENTRY_BYTES, ZipArchive};

    let mut archive = ZipArchive::open(zip_path).ok()?;
    let lrc_entries: Vec<zip::ZipEntry> = archive
        .entries()
        .iter()
        .filter(|e| !e.is_encrypted() && e.is_supported_method())
        .filter(|e| matches!(zip::entry_ext_lower(&e.name).as_str(), "lrc" | "yrc"))
        .take(MAX_SCAN)
        .cloned()
        .collect();
    if lrc_entries.is_empty() {
        return None;
    }

    let audio_dir = zip::entry_dir(audio_entry);
    let audio_stem = zip::entry_stem(audio_entry);
    let same_dir: Vec<&zip::ZipEntry> = lrc_entries.iter().filter(|e| zip::entry_dir(&e.name).eq_ignore_ascii_case(audio_dir)).collect();
    let all_refs: Vec<&zip::ZipEntry> = lrc_entries.iter().collect();

    let hit = match_zip_lrc_pool(&same_dir, audio_stem, is_cue, title, artist)
        .or_else(|| match_zip_lrc_pool(&all_refs, audio_stem, is_cue, title, artist))?;

    let bytes = archive.read_bytes(hit, MAX_SMALL_ENTRY_BYTES).ok()?;
    Some((hit.name.clone(), bytes))
}

fn match_zip_lrc_pool<'a>(pool: &[&'a crate::media::zip::ZipEntry], audio_stem: &str, is_cue: bool, title: &str, artist: &str) -> Option<&'a crate::media::zip::ZipEntry> {
    use crate::media::zip;
    if pool.is_empty() {
        return None;
    }
    // 1. 同名（非 CUE），.lrc 优先于 .yrc
    if !is_cue {
        for ext in ["lrc", "yrc"] {
            if let Some(&e) = pool.iter().find(|e| zip::entry_ext_lower(&e.name) == ext && zip::entry_stem(&e.name).eq_ignore_ascii_case(audio_stem)) {
                return Some(e);
            }
        }
    }
    // 2. 候选名精确匹配（艺人 - 曲目 / 曲目 - 艺人 / 曲目）
    let cand_stems: Vec<String> = candidate_names(title, artist)
        .into_iter()
        .map(|n| n.strip_suffix(".lrc").unwrap_or(&n).to_string())
        .collect();
    for cs in &cand_stems {
        for ext in ["lrc", "yrc"] {
            if let Some(&e) = pool.iter().find(|e| zip::entry_ext_lower(&e.name) == ext && zip::entry_stem(&e.name).eq_ignore_ascii_case(cs)) {
                return Some(e);
            }
        }
    }
    // 3. 模糊匹配（与本地目录完全一致的评分规则；同条目 .lrc 优先于 .yrc）
    let mut best: Option<(u32, bool, &'a zip::ZipEntry)> = None;
    let mut tie = false;
    let scorer = FuzzyScorer::new(audio_stem, is_cue, title, artist)?;
    for &e in pool {
        let stem = zip::entry_stem(&e.name);
        let score = scorer.score(stem);
        if score == 0 {
            continue;
        }
        let is_lrc = zip::entry_ext_lower(&e.name) == "lrc";
        match &best {
            Some((s, _, _)) if *s > score => {}
            Some((s, prev_lrc, prev_e)) if *s == score => {
                // 同主干名的 .lrc 与 .yrc 共存时不视作平局，优先 .lrc
                if zip::entry_stem(&prev_e.name).eq_ignore_ascii_case(stem) && is_lrc != *prev_lrc {
                    if is_lrc {
                        best = Some((score, true, e));
                    }
                } else {
                    tie = true;
                }
            }
            _ => {
                best = Some((score, is_lrc, e));
                tie = false;
            }
        }
    }
    if tie { None } else { best.map(|(_, _, e)| e) }
}

struct FuzzyScorer {
    title: String,
    base: String,
    artist: String,
    audio_stem: String,
    is_cue: bool,
    track_ver: super::query::VersionFlags,
    allow_ver: super::query::VersionFlags,
}

impl FuzzyScorer {
    fn new(audio_stem_raw: &str, is_cue: bool, title_raw: &str, artist_raw: &str) -> Option<Self> {
        let title = normalize_match_key(title_raw);
        if title.is_empty() {
            return None;
        }
        Some(Self {
            title,
            base: normalize_match_key(base_title(title_raw)),
            artist: normalize_match_key(artist_raw),
            audio_stem: normalize_match_key(audio_stem_raw),
            is_cue,
            track_ver: super::query::VersionFlags::from_texts([title_raw]),
            allow_ver: super::query::VersionFlags::from_texts([title_raw, artist_raw]),
        })
    }

    fn score(&self, stem: &str) -> u32 {
        let k = normalize_match_key(stem);
        let kb = normalize_match_key(base_title(stem));
        let file_ver = super::query::VersionFlags::from_texts([stem]);
        if (self.is_cue || k != self.audio_stem) && (!self.allow_ver.accepts_candidate(file_ver) || (self.track_ver.alters_tempo() && !file_ver.alters_tempo())) {
            return 0;
        }
        if !self.is_cue && k == self.audio_stem {
            100
        } else if !self.artist.is_empty() && (k == format!("{}{}", self.artist, self.title) || k == format!("{}{}", self.title, self.artist)) {
            95
        } else if k == self.title {
            90
        } else if !self.base.is_empty() && (kb == self.base || k == self.base || kb == self.title) {
            80
        } else {
            0
        }
    }
}

fn candidate_names(title: &str, artist: &str) -> Vec<String> {
    let mut v = Vec::new();
    if title.is_empty() {
        return v;
    }
    if !artist.is_empty() {
        v.push(format!("{} - {}.lrc", sanitize_file_name(artist), sanitize_file_name(title)));
        v.push(format!("{} - {}.lrc", sanitize_file_name(title), sanitize_file_name(artist)));
    }
    v.push(format!("{}.lrc", sanitize_file_name(title)));
    v
}

fn fuzzy_in_dir(dir: &Path, q: &LrcQuery) -> Option<PathBuf> {
    let scorer = FuzzyScorer::new(&crate::util::file_stem(q.audio), q.is_cue, q.title, q.artist)?;
    let mut best: Option<(u32, PathBuf)> = None;
    let mut tie = false;
    let entries = std::fs::read_dir(dir).ok()?;
    for e in entries.flatten().take(MAX_SCAN * 4) {
        let p = e.path();
        if !matches!(crate::util::ext_lower(&p).as_str(), "lrc" | "yrc") {
            continue;
        }
        let stem = crate::util::file_stem(&p);
        let score = scorer.score(&stem);
        if score == 0 {
            continue;
        }
        match &best {
            Some((s, _)) if *s > score => {}
            Some((s, _)) if *s == score => tie = true,
            _ => {
                best = Some((score, p));
                tie = false;
            }
        }
    }
    if tie { None } else { best.map(|(_, p)| p) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_matches_real_world_names() {
        let dir = std::env::temp_dir().join(format!("ap3_lrc_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["七月七日晴.lrc", "暮色回响 (电影《默杀》推广曲).lrc", "其他歌.lrc", "许慧欣 - 七月七日晴.flac"] {
            std::fs::write(dir.join(f), b"").unwrap();
        }
        let dirs = [];
        let find = |audio: &str, title: &str, artist: &str| {
            find_lrc(&LrcQuery { audio: &dir.join(audio), is_cue: false, title, artist, dirs: &dirs })
                .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        };
        assert_eq!(find("许慧欣 - 七月七日晴.flac", "七月七日晴", "许慧欣").as_deref(), Some("七月七日晴.lrc"));
        assert_eq!(find("张韶涵-暮色回响.flac", "暮色回响", "张韶涵").as_deref(), Some("暮色回响 (电影《默杀》推广曲).lrc"));
        assert_eq!(find("x.flac", "不存在", "谁").as_deref(), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
