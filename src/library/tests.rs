use std::collections::HashSet;
use std::path::PathBuf;

use super::scan::natural_cmp;
use super::*;

fn track(path: &str, title: &str, artist: &str, dur: f64) -> Track {
    Track { path: PathBuf::from(path), title: title.into(), artist: artist.into(), duration: dur, ..Default::default() }
}

#[test]
fn natural_sort() {
    let mut v = vec!["10.mp3", "2.mp3", "1.mp3", "a10", "A2", "01.x"];
    v.sort_by(|a, b| natural_cmp(a, b));
    assert_eq!(v, vec!["1.mp3", "01.x", "2.mp3", "10.mp3", "A2", "a10"]);
}

#[test]
fn lists_and_special() {
    let mut lib = Library::default();
    assert_eq!(lib.lists.len(), 4);
    let a = lib.upsert(track(r"C:\a.mp3", "晴天", "周杰伦", 269.0));
    let b = lib.upsert(track(r"C:\b.mp3", "Apple", "Zed", 100.0));
    let c = lib.upsert(track(r"C:\c.mp3", "传奇", "王菲", 300.0));
    // 去重：同一路径再次导入得到同一个 id，并保留播放次数
    lib.track_mut(a).unwrap().play_count = 5;
    assert_eq!(lib.upsert(track(r"C:\a.mp3", "晴天(新标签)", "周杰伦", 269.0)), a);
    assert_eq!(lib.track(a).unwrap().play_count, 5);

    let user = lib.create_list("我的");
    assert_eq!(lib.lists.iter().position(|l| l.id == user), Some(2), "自建列表在喜爱之前");
    assert_eq!(lib.add_to_list(user, &[a, b, c, a], None), 3);
    lib.move_in_list(user, &HashSet::from([c]), 0);
    assert_eq!(lib.list(user).unwrap().tracks, vec![c, a, b]);
    lib.sort_list(user, SortBy::Title);
    // Apple < chuan qi < qing tian
    assert_eq!(lib.list(user).unwrap().tracks, vec![b, c, a]);
    lib.sort_list(user, SortBy::Duration);
    assert_eq!(lib.list(user).unwrap().tracks, vec![b, a, c]);

    assert!(lib.toggle_favorite(a));
    assert!(lib.is_favorite(a));
    lib.set_banned(b, true);
    assert!(lib.is_banned(b));
    let all = lib.all_track_ids();
    assert!(all.contains(&a) && all.contains(&b), "被禁曲目仍在自建列表中");
    lib.remove_from_list(user, &HashSet::from([b]));
    assert!(!lib.all_track_ids().contains(&b), "只在不再播放列表中的曲目不算全部曲目");

    assert!(!lib.delete_list(lib.special_id(ListKind::Favorite)), "特殊列表不能删除");
    assert!(lib.rename_list(user, "新名字"));

    // 保存/读取往返
    let dir = std::env::temp_dir().join(format!("ap3_lib_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("library.json");
    crate::config::store::save_bytes(&f, &lib.to_bytes()).unwrap();
    let mut back = Library::load(&f);
    assert_eq!(back.lists.len(), lib.lists.len());
    assert!(back.is_favorite(a) && back.is_banned(b));
    assert_eq!(back.list(user).unwrap().name, "新名字");
    let d = back.upsert(track(r"C:\d.mp3", "", "", 1.0));
    assert!(d > c, "新 id 不与旧 id 冲突");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// 生成一段合法 PCM 16-bit 立体声 WAV 字节（`secs` 秒）。
fn make_wav(sample_rate: u32, secs: u32) -> Vec<u8> {
    let channels: u16 = 2;
    let bits: u16 = 16;
    let frames = sample_rate * secs;
    let data_len = frames * channels as u32 * (bits as u32 / 8);
    let mut b = Vec::with_capacity(44 + data_len as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data_len).to_le_bytes());
    b.extend_from_slice(b"WAVE");
    b.extend_from_slice(b"fmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes()); // PCM
    b.extend_from_slice(&channels.to_le_bytes());
    b.extend_from_slice(&sample_rate.to_le_bytes());
    b.extend_from_slice(&(sample_rate * channels as u32 * 2).to_le_bytes());
    b.extend_from_slice(&(channels * 2).to_le_bytes());
    b.extend_from_slice(&bits.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data_len.to_le_bytes());
    for i in 0..frames {
        let s = (((i as f32 * 440.0 * std::f32::consts::TAU / sample_rate as f32).sin()) * 8000.0) as i16;
        b.extend_from_slice(&s.to_le_bytes());
        b.extend_from_slice(&s.to_le_bytes());
    }
    b
}

/// 生成最简合法 Stored ZIP（供端到端测试用）。
fn make_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut cd = Vec::new();
    for &(name_str, data) in entries {
        let name = name_str.as_bytes();
        let lfh_off = out.len() as u32;
        let crc = crate::audio::codec::crc32(data);
        let flags: u16 = 0x0800; // UTF-8
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name);
        out.extend_from_slice(data);

        cd.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&flags.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&crc.to_le_bytes());
        cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
        cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
        cd.extend_from_slice(&(name.len() as u16).to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&lfh_off.to_le_bytes());
        cd.extend_from_slice(name);
    }
    let cd_off = out.len() as u32;
    let cd_len = cd.len() as u32;
    out.extend_from_slice(&cd);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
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
fn zip_import_play_lyrics_cover_and_cue() {
    use std::sync::{Arc, atomic::Ordering};
    use parking_lot::Mutex;

    let dir = std::env::temp_dir().join(format!("ap3_zip_e2e_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let wav_1s = make_wav(44100, 1);
    let wav_4s = make_wav(44100, 4);
    let cover_bytes = b"BMfake-cover";
    let cue_text = "PERFORMER \"周杰伦\"\nTITLE \"叶惠美\"\nFILE \"album.wav\" WAVE\n\
        TRACK 01 AUDIO\n  TITLE \"以父之名\"\n  INDEX 01 00:00:00\n\
        TRACK 02 AUDIO\n  TITLE \"晴天\"\n  INDEX 01 00:02:00\n";

    let zip_path = dir.join("合辑.zip");
    let zip_bytes = make_zip(&[
        ("Music/01. 许慧欣 - 七月七日晴.wav", &wav_1s),
        ("Music/01. 许慧欣 - 七月七日晴.lrc", "[00:00.50]同目录同名歌词".as_bytes()),
        ("Music/02. 张韶涵 - 暮色回响.wav", &wav_1s),
        ("Lyrics/暮色回响.lrc", "[00:00.50]跨目录兄弟歌词".as_bytes()),
        ("Music/cover.jpg", cover_bytes),
        ("CUEAlbum/album.wav", &wav_4s),
        ("CUEAlbum/album.cue", cue_text.as_bytes()),
        ("CUEAlbum/晴天.lrc", "[00:01.00]故事的小黄花".as_bytes()),
    ]);
    std::fs::write(&zip_path, zip_bytes).unwrap();

    // 1. 通过 spawn_import 导入 ZIP
    let collected = Arc::new(Mutex::new(Vec::new()));
    let sink_buf = collected.clone();
    let job = super::scan::spawn_import(vec![zip_path.clone()], move |batch| {
        sink_buf.lock().extend(batch);
    });
    while !job.finished.load(Ordering::Acquire) {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let tracks = collected.lock().clone();
    // 2 首单曲 + 2 首 CUE 分轨（album.wav 被 CUE 覆盖不单独导入）
    assert_eq!(tracks.len(), 4, "tracks: {tracks:?}");

    // 2. 曲库去重 + JSON 持久化往返
    let mut lib = Library::default();
    let ids: Vec<_> = tracks.iter().cloned().map(|t| lib.upsert(t)).collect();
    let ids_again: Vec<_> = tracks.iter().cloned().map(|t| lib.upsert(t)).collect();
    assert_eq!(ids, ids_again, "同 ZIP 条目重复导入应去重为同一 TrackId");
    let user_list = lib.create_list("ZIP测试");
    lib.add_to_list(user_list, &ids, None);

    let lib_file = dir.join("library.json");
    crate::config::store::save_bytes(&lib_file, &lib.to_bytes()).unwrap();
    let reloaded = Library::load(&lib_file);
    assert_eq!(reloaded.tracks.len(), 4);

    // 3. 验证单曲1：真实解码 + 包内同目录同名歌词 + 包内封面
    let t1 = tracks.iter().find(|t| t.title == "七月七日晴").expect("t1");
    assert_eq!(t1.artist, "许慧欣");
    assert!(t1.duration > 0.9 && t1.duration < 1.1, "dur={}", t1.duration);
    let e1 = t1.archive_entry.as_deref().unwrap();
    let cached1 = crate::media::zip::materialize(&t1.path, e1).unwrap();
    let mut src = crate::audio::source::open_source(&cached1).unwrap();
    assert_eq!(src.spec().rate, 44100);
    let mut pcm = Vec::new();
    assert!(src.read(&mut pcm).unwrap() > 0);

    let (lyr1, lsrc1) = crate::lyrics::load(&crate::lyrics::LyricRequest {
        audio: &cached1,
        archive: Some((&t1.path, e1)),
        is_cue: false,
        title: &t1.display_title(),
        artist: &t1.artist,
        linked: None,
        unlinked: false,
        search_dirs: &[],
    })
    .expect("应匹配到包内同目录同名歌词");
    assert_eq!(lsrc1, crate::lyrics::LyricSource::Archive(zip_path.clone(), "Music/01. 许慧欣 - 七月七日晴.lrc".into()));
    assert_eq!(lyr1.lines[0].text, "同目录同名歌词");

    let cov1 = crate::media::cover::find_cover(&crate::media::cover::CoverRequest {
        audio: &cached1,
        archive: Some((&t1.path, e1)),
        linked: None,
        unlinked: false,
        embedded: true,
        local: true,
    });
    assert_eq!(cov1.as_deref(), Some(&cover_bytes[..]));

    // 4. 验证单曲2：匹配到包内 Lyrics/ 兄弟目录歌词
    let t2 = tracks.iter().find(|t| t.title == "暮色回响").expect("t2");
    let e2 = t2.archive_entry.as_deref().unwrap();
    let (lyr2, lsrc2) = crate::lyrics::load(&crate::lyrics::LyricRequest {
        audio: Path::new(""),
        archive: Some((&t2.path, e2)),
        is_cue: false,
        title: &t2.display_title(),
        artist: &t2.artist,
        linked: None,
        unlinked: false,
        search_dirs: &[],
    })
    .expect("应匹配到包内 Lyrics/ 目录歌词");
    assert_eq!(lsrc2, crate::lyrics::LyricSource::Archive(zip_path.clone(), "Lyrics/暮色回响.lrc".into()));
    assert_eq!(lyr2.lines[0].text, "跨目录兄弟歌词");

    // 5. 验证包内 CUE 分轨与分轨歌词
    let t_cue2 = tracks.iter().find(|t| t.title == "晴天").expect("cue track 2");
    assert!(t_cue2.is_cue());
    assert_eq!(t_cue2.artist, "周杰伦");
    assert_eq!(t_cue2.album, "叶惠美");
    assert!((t_cue2.duration - 2.0).abs() < 0.1, "cue dur={}", t_cue2.duration);
    let ec2 = t_cue2.archive_entry.as_deref().unwrap();
    let (lyrc, lsrcc) = crate::lyrics::load(&crate::lyrics::LyricRequest {
        audio: Path::new(""),
        archive: Some((&t_cue2.path, ec2)),
        is_cue: true,
        title: &t_cue2.display_title(),
        artist: &t_cue2.artist,
        linked: None,
        unlinked: false,
        search_dirs: &[],
    })
    .expect("应匹配到包内 CUE 分轨歌词");
    assert_eq!(lsrcc, crate::lyrics::LyricSource::Archive(zip_path.clone(), "CUEAlbum/晴天.lrc".into()));
    assert_eq!(lyrc.lines[0].text, "故事的小黄花");

    // 6. m3u8 导出：同一 ZIP 只写一次
    let m3u = dir.join("out.m3u8");
    let refs: Vec<&Track> = tracks.iter().collect();
    super::playlist_io::write_m3u8(&m3u, &refs).unwrap();
    let m3u_text = std::fs::read_to_string(&m3u).unwrap();
    assert_eq!(m3u_text.matches("合辑.zip").count(), 1);

    let _ = std::fs::remove_dir_all(&dir);
}
