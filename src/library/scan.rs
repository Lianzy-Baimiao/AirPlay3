//! 导入：展开文件夹（自然排序）、播放列表、CUE；多线程读取标签，按顺序分批交给调用方合并。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use parking_lot::Mutex;

use super::model::{CueRef, Track};
use crate::media::{cue, is_archive_ext, is_audio_ext, is_playlist_ext, metadata, zip};

#[derive(Default)]
pub struct ImportJob {
    pub total: AtomicUsize,
    pub done: AtomicUsize,
    pub finished: AtomicBool,
    pub cancel: AtomicBool,
}

/// 自然排序："2.mp3" < "10.mp3"
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, _) => return std::cmp::Ordering::Less,
            (_, None) => return std::cmp::Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut n = String::new();
                    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
                        n.push(c);
                        it.next();
                    }
                    n.trim_start_matches('0').to_string()
                };
                let (n, m) = (take(&mut x), take(&mut y));
                match n.len().cmp(&m.len()).then_with(|| n.cmp(&m)) {
                    std::cmp::Ordering::Equal => {}
                    o => return o,
                }
            }
            (Some(c), Some(d)) => {
                let (c, d) = (c.to_lowercase().next().unwrap_or(c), d.to_lowercase().next().unwrap_or(d));
                if c != d {
                    return c.cmp(&d);
                }
                x.next();
                y.next();
            }
        }
    }
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>, cancel: &AtomicBool) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let (mut files, mut dirs) = (Vec::new(), Vec::new());
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        let name = e.file_name().to_string_lossy().into_owned();
        if ft.is_dir() {
            if !name.starts_with('$') && !name.eq_ignore_ascii_case("System Volume Information") {
                dirs.push((name, e.path()));
            }
        } else if ft.is_file() {
            files.push((name, e.path()));
        }
    }
    files.sort_by(|a, b| natural_cmp(&a.0, &b.0));
    dirs.sort_by(|a, b| natural_cmp(&a.0, &b.0));
    out.extend(files.into_iter().map(|f| f.1));
    for (_, d) in dirs {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        walk(&d, out, cancel);
    }
}

/// 展开输入为 (音频文件, CUE 文件)，保持顺序；被 CUE 引用的整轨音频不再单独导入。
fn collect(inputs: &[PathBuf], cancel: &AtomicBool) -> Vec<PathBuf> {
    let mut flat = Vec::new();
    for p in inputs {
        if p.is_dir() {
            walk(p, &mut flat, cancel);
        } else if is_playlist_ext(&crate::util::ext_lower(p)) {
            flat.extend(super::playlist_io::read_playlist(p).into_iter().filter(|f| f.is_file()));
        } else {
            flat.push(p.clone());
        }
    }
    let covered: HashSet<String> = flat
        .iter()
        .filter(|p| crate::util::ext_lower(p) == "cue")
        .filter_map(|p| cue::read_cue_file(p))
        .flat_map(|s| s.tracks.into_iter().map(|t| t.file.to_string_lossy().to_lowercase()))
        .collect();
    let mut seen = HashSet::new();
    flat.into_iter()
        .filter(|p| {
            let ext = crate::util::ext_lower(p);
            (ext == "cue" || is_audio_ext(&ext) || is_archive_ext(&ext)) && !covered.contains(&p.to_string_lossy().to_lowercase())
        })
        .filter(|p| seen.insert(p.clone()))
        .collect()
}

fn read_zip_entry_tags(archive: &mut zip::ZipArchive, entry: &zip::ZipEntry, ext: &str) -> Option<metadata::TagInfo> {
    if entry.method == zip::METHOD_STORED {
        let sub = archive.open_stored_slice(entry).ok()?;
        return metadata::read_tags_from_reader(sub, ext);
    }
    if entry.method == zip::METHOD_DEFLATE && entry.uncompressed_size <= zip::IMPORT_MEM_TAG_LIMIT {
        let bytes = archive.read_bytes(entry, zip::IMPORT_MEM_TAG_LIMIT).ok()?;
        return metadata::read_tags_from_reader(std::io::Cursor::new(bytes), ext);
    }
    None
}

/// 展开 ZIP 压缩包中的音频与包内 CUE 分轨（按自然排序，跳过加密条目与被包内 CUE 引用的整轨）。
fn zip_tracks(zip_path: &Path, cancel: &AtomicBool) -> Vec<Track> {
    let mut archive = match zip::ZipArchive::open(zip_path) {
        Ok(a) => a,
        Err(e) => {
            log::warn!("无法读取压缩包 {}: {e}", zip_path.display());
            return Vec::new();
        }
    };
    let mut entries: Vec<zip::ZipEntry> = archive
        .entries()
        .iter()
        .filter(|e| !e.is_encrypted() && e.is_supported_method())
        .cloned()
        .collect();
    entries.sort_by(|a, b| natural_cmp(&a.name, &b.name));
    let all_names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();

    // 先解析包内 CUE，找出被分轨引用的整轨音频
    let mut parsed_cues: HashMap<String, cue::CueSheet> = HashMap::new();
    let mut covered: HashSet<String> = HashSet::new();
    for e in &entries {
        if zip::entry_ext_lower(&e.name) != "cue" {
            continue;
        }
        let Ok(bytes) = archive.read_bytes(e, zip::MAX_SMALL_ENTRY_BYTES) else { continue };
        let sheet = cue::parse_in_zip(&crate::util::text::decode_text(&bytes), &e.name, &all_names);
        if sheet.tracks.is_empty() {
            continue;
        }
        for ct in &sheet.tracks {
            let target = ct.file.to_string_lossy().to_lowercase();
            if entries.iter().any(|x| x.name.to_lowercase() == target) {
                covered.insert(target);
            }
        }
        parsed_cues.insert(e.name.clone(), sheet);
    }

    let entry_by_lower: HashMap<String, zip::ZipEntry> = entries.iter().map(|e| (e.name.to_lowercase(), e.clone())).collect();
    let mut cue_durations: HashMap<String, f64> = HashMap::new();
    let mut out = Vec::new();
    let now = crate::util::now_secs();
    let zip_album_fallback = crate::util::file_stem(zip_path);

    for e in &entries {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let ext = zip::entry_ext_lower(&e.name);
        if ext == "cue" {
            let Some(sheet) = parsed_cues.get(&e.name) else { continue };
            let year = sheet.date.get(..4).and_then(|y| y.parse().ok());
            for ct in &sheet.tracks {
                let target_lower = ct.file.to_string_lossy().to_lowercase();
                let Some(audio_entry) = entry_by_lower.get(&target_lower) else { continue };
                let file_len = *cue_durations.entry(audio_entry.name.clone()).or_insert_with(|| {
                    let aext = zip::entry_ext_lower(&audio_entry.name);
                    read_zip_entry_tags(&mut archive, audio_entry, &aext).map_or(0.0, |t| t.duration)
                });
                let end = ct.end.unwrap_or(file_len);
                let duration = if ct.end.is_some() || file_len > ct.start { (end - ct.start).max(0.0) } else { 0.0 };
                out.push(Track {
                    path: zip_path.to_path_buf(),
                    archive_entry: Some(audio_entry.name.clone()),
                    cue: Some(CueRef { sheet: PathBuf::from(&e.name), index: ct.number, start: ct.start, end: ct.end }),
                    title: if ct.title.is_empty() { format!("Track {:02}", ct.number) } else { ct.title.clone() },
                    artist: ct.performer.clone(),
                    album: sheet.title.clone(),
                    album_artist: sheet.performer.clone(),
                    genre: sheet.genre.clone(),
                    year,
                    track_no: Some(ct.number),
                    duration,
                    added: now,
                    ..Default::default()
                });
            }
            continue;
        }
        if !is_audio_ext(&ext) || covered.contains(&e.name.to_lowercase()) {
            continue;
        }
        let (g_artist, g_title) = metadata::guess_from_filename(zip::entry_as_path(&e.name));
        let tag = read_zip_entry_tags(&mut archive, e, &ext).unwrap_or_default();
        let album = if !tag.album.is_empty() {
            tag.album
        } else {
            zip::entry_parent_folder(&e.name).unwrap_or(&zip_album_fallback).to_string()
        };
        out.push(Track {
            path: zip_path.to_path_buf(),
            archive_entry: Some(e.name.clone()),
            title: if tag.title.is_empty() { g_title } else { tag.title },
            artist: if tag.artist.is_empty() { g_artist } else { tag.artist },
            album,
            album_artist: tag.album_artist,
            genre: tag.genre,
            year: tag.year,
            track_no: tag.track_no,
            disc_no: tag.disc_no,
            duration: tag.duration,
            sample_rate: tag.sample_rate,
            channels: tag.channels,
            bitrate: tag.bitrate,
            added: now,
            ..Default::default()
        });
    }
    out
}

fn file_track(path: &Path) -> Track {
    let (g_artist, g_title) = metadata::guess_from_filename(path);
    let tag = metadata::read_tags(path).unwrap_or_default();
    let mut duration = tag.duration;
    if duration <= 0.0 {
        duration = crate::audio::probe_duration(path).unwrap_or(0.0);
    }
    Track {
        path: path.to_path_buf(),
        title: if tag.title.is_empty() { g_title } else { tag.title },
        artist: if tag.artist.is_empty() { g_artist } else { tag.artist },
        album: tag.album,
        album_artist: tag.album_artist,
        genre: tag.genre,
        year: tag.year,
        track_no: tag.track_no,
        disc_no: tag.disc_no,
        duration,
        sample_rate: tag.sample_rate,
        channels: tag.channels,
        bitrate: tag.bitrate,
        added: crate::util::now_secs(),
        ..Default::default()
    }
}

fn cue_tracks(sheet_path: &Path, durations: &mut HashMap<PathBuf, f64>) -> Vec<Track> {
    let Some(sheet) = cue::read_cue_file(sheet_path) else { return Vec::new() };
    let year = sheet.date.get(..4).and_then(|y| y.parse().ok());
    sheet
        .tracks
        .iter()
        .map(|ct| {
            let file_len = *durations.entry(ct.file.clone()).or_insert_with(|| {
                metadata::read_tags(&ct.file).map(|t| t.duration).filter(|d| *d > 0.0).or_else(|| crate::audio::probe_duration(&ct.file)).unwrap_or(0.0)
            });
            let end = ct.end.unwrap_or(file_len);
            Track {
                path: ct.file.clone(),
                cue: Some(CueRef { sheet: sheet_path.to_path_buf(), index: ct.number, start: ct.start, end: ct.end }),
                title: if ct.title.is_empty() { format!("Track {:02}", ct.number) } else { ct.title.clone() },
                artist: ct.performer.clone(),
                album: sheet.title.clone(),
                album_artist: sheet.performer.clone(),
                genre: sheet.genre.clone(),
                year,
                track_no: Some(ct.number),
                duration: (end - ct.start).max(0.0),
                added: crate::util::now_secs(),
                ..Default::default()
            }
        })
        .collect()
}

/// 在后台线程导入文件/文件夹/列表。`sink` 按输入顺序收到分批的曲目（在后台线程调用）。
pub fn spawn_import(inputs: Vec<PathBuf>, sink: impl Fn(Vec<Track>) + Send + 'static) -> Arc<ImportJob> {
    let job = Arc::new(ImportJob::default());
    let j = job.clone();
    let spawn = std::thread::Builder::new().name("import".into()).spawn(move || {
        crate::platform::com::init_mta();
        let files = collect(&inputs, &j.cancel);
        j.total.store(files.len(), Ordering::Relaxed);
        let results: Vec<Mutex<Option<Vec<Track>>>> = files.iter().map(|_| Mutex::new(None)).collect();
        let (next, durations) = (AtomicUsize::new(0), Mutex::new(HashMap::new()));
        let workers = std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(1, 4);
        let active = AtomicUsize::new(workers);
        std::thread::scope(|s| {
            for _ in 0..workers {
                s.spawn(|| {
                    crate::platform::com::init_mta();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= files.len() || j.cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        let p = &files[i];
                        let ext = crate::util::ext_lower(p);
                        let t = if ext == "cue" {
                            cue_tracks(p, &mut durations.lock())
                        } else if is_archive_ext(&ext) {
                            zip_tracks(p, &j.cancel)
                        } else {
                            vec![file_track(p)]
                        };
                        *results[i].lock() = Some(t);
                        j.done.fetch_add(1, Ordering::Relaxed);
                    }
                    active.fetch_sub(1, Ordering::AcqRel);
                });
            }
            let mut flushed = 0;
            loop {
                let all_done = active.load(Ordering::Acquire) == 0;
                let mut batch = Vec::new();
                while flushed < files.len() {
                    match results[flushed].lock().take() {
                        Some(t) => batch.extend(t),
                        None if all_done => {}
                        None => break,
                    }
                    flushed += 1;
                }
                if !batch.is_empty() {
                    sink(batch);
                }
                if all_done || flushed >= files.len() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(120));
            }
        });
        j.finished.store(true, Ordering::Release);
    });
    if spawn.is_err() {
        job.finished.store(true, Ordering::Release);
    }
    job
}
