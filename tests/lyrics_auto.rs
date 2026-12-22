//! 自动歌词回归：真实标签读取 → 播放刷新 → HTTP 搜索 → 保存关联 → 再次加载。
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, atomic::{AtomicBool, Ordering}, mpsc};
use std::time::{Duration, Instant};

use airplay3::config::{DataDirs, Settings};
use airplay3::library::{Library, Track};
use airplay3::lyrics::online::{self, Provider};
use airplay3::player::{Player, nowplaying::SharedNow};
use lofty::config::WriteOptions;
use lofty::prelude::*;
use lofty::tag::{Tag, TagType};

const SYNCED: &str = "[00:01.00]第一行\n[00:02.00]第二行\n[00:03.00]第三行\n[00:04.00]第四行\n[00:05.00]第五行";

struct Fixture {
    root: PathBuf,
    stop: Arc<AtomicBool>,
    server: Option<std::thread::JoinHandle<()>>,
    settings: Settings,
}

impl Fixture {
    fn new() -> Self {
        Self::with_results(serde_json::json!([{
            "id": "test", "title": "测试歌曲", "artist": "测试歌手", "duration": 226.5, "lrc": SYNCED
        }]))
    }

    fn with_results(results: serde_json::Value) -> Self {
        let root = std::env::temp_dir().join(format!("airplay3-lyrics-test-{}-{}", std::process::id(), fastrand::u64(..)));
        std::fs::create_dir_all(&root).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let body = results.to_string();
        let server = std::thread::spawn(move || {
            while !stopping.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        stream.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
                        let mut request = Vec::new();
                        let mut buf = [0; 1024];
                        for _ in 0..2 {
                            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                                match stream.read(&mut buf) {
                                    Ok(0) | Err(_) => break,
                                    Ok(n) => request.extend_from_slice(&buf[..n]),
                                }
                            }
                            if !request.starts_with(b"CONNECT ") { break; }
                            stream.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n").unwrap();
                            request.clear();
                        }
                        let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                        let _ = stream.write_all(response.as_bytes());
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(2)),
                    Err(e) => panic!("fixture server: {e}"),
                }
            }
        });
        let mut settings = Settings::default();
        settings.lyrics.auto_download = true;
        settings.lyrics.download_lyric = true;
        settings.lyrics.source = Provider::LrcApi;
        settings.lyrics.album_pic = false;
        settings.lyrics.artist_pic = false;
        settings.lyrics.embedded_pic = false;
        settings.lyrics.local_pic = false;
        settings.network.lrcapi_url = format!("http://127.0.0.1:{port}");
        // 显式使用本地代理，隔离宿主机的环境变量 / Windows 系统代理。
        settings.network.proxy_enabled = true;
        settings.network.host = "127.0.0.1".into();
        settings.network.port = port;
        Self { root, stop, server: Some(server), settings }
    }

    fn track(&self, embedded: &str) -> Track {
        let path = self.root.join("test.wav");
        let wav = b"RIFF\x26\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x02\0\0\0\0\0";
        std::fs::write(&path, wav).unwrap();
        let mut tag = Tag::new(TagType::Id3v2);
        tag.insert_text(ItemKey::UnsyncLyrics, embedded.into());
        tag.save_to_path(&path, WriteOptions::default()).unwrap();
        assert_eq!(airplay3::media::metadata::read_embedded_lyrics(&path).as_deref(), Some(embedded));
        Track { path, title: "测试歌曲".into(), artist: "测试歌手".into(), duration: 226.441, ..Default::default() }
    }
}

#[test]
fn lyric_search_excludes_results_without_valid_timing() {
    let f = Fixture::with_results(serde_json::json!([
        {"id": "synced", "title": "歌曲", "lrc": SYNCED},
        {"id": "plain", "title": "歌曲", "lrc": "没有时间轴的简体歌词\n第二行"},
        {"id": "broken", "title": "歌曲", "lrc": "[00:bad]一句\n[01:bad]二句\n[02:bad]三句\n[03:bad]四句\n[04:bad]五句"},
        {"id": "empty", "title": "歌曲", "lrc": "[00:01]\n[00:02]\n[00:03]\n[00:04]\n[00:05]"}
    ]));
    let results = online::search(&f.settings.network, &[Provider::LrcApi], "歌曲", "").unwrap();
    assert_eq!(results.iter().map(|c| c.key.as_str()).collect::<Vec<_>>(), ["synced"], "搜索结果只能包含有有效时间轴和正文的歌词");
}

#[test]
fn invalid_download_cannot_overwrite_existing_lyrics() {
    let f = Fixture::new();
    let c = online::Candidate { provider: Provider::Lrclib, key: "plain".into(), title: "歌曲".into(), artist: String::new(), album: String::new(), duration: 0.0, lyrics: Some("没有时间轴的简体歌词".into()), cover: String::new() };
    let path = online::save(SYNCED, &c, &f.root, &c.title, &c.artist).unwrap();
    let before = std::fs::read(&path).unwrap();
    assert!(online::fetch(&f.settings.network, &c).is_err());
    assert!(online::save(c.lyrics.as_ref().unwrap(), &c, &f.root, &c.title, &c.artist).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), before, "异常歌词不得覆盖已保存的同步歌词");
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.server.take().unwrap().join().unwrap();
        assert!(self.root.is_absolute() && self.root.starts_with(std::env::temp_dir()));
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn automatic_download_replaces_embedded_plain_text() {
    let f = Fixture::new();
    let t = f.track("【音乐资源站】更多打包资源下载");
    check_automatic_download(&f, t);
}

#[test]
fn automatic_download_recovers_legacy_plain_file() {
    let f = Fixture::new();
    let mut t = f.track("无内嵌同步歌词");
    let path = f.root.join("legacy.lrc");
    std::fs::write(&path, "旧版下载的纯文本\n没有时间轴").unwrap();
    t.lyric_path = Some(path);
    check_automatic_download(&f, t);
}

fn check_automatic_download(f: &Fixture, t: Track) {
    let manual = online::search(&f.settings.network, &[Provider::LrcApi], &t.title, &t.artist).unwrap();
    assert_eq!(online::fetch(&f.settings.network, &manual[0]).unwrap(), SYNCED, "手动能够下载");
    let mut lib = Library::default();
    let id = lib.upsert(t);
    let (tx, rx) = mpsc::channel();
    let player = Player::new(DataDirs { root: f.root.clone() }, f.settings.clone(), lib, Arc::new(move || { let _ = tx.send(()); }));
    player.core.lock().queue.current = Some(id);
    let now: SharedNow = Default::default();
    player.refresh_now_playing(&now, false);
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if now.lock().lyrics.as_ref().is_some_and(|l| l.synced) { break; }
        if rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).is_err() { break; }
    }
    let n = now.lock();
    assert!(n.lyrics.as_ref().is_some_and(|l| l.synced), "手动下载成功，但自动下载被内嵌纯文本拦住：{:?}", n.lyrics);
    drop(n);
    let path = player.core.lock().lib.track(id).unwrap().lyric_path.clone().expect("下载后应保存关联");
    assert!(path.is_file());
    assert!(airplay3::lyrics::read_lrc_file(&path).unwrap().synced);
    // 再次播放直接读保存的文件，仍然优先于原音频内的广告。
    let reloaded: SharedNow = Default::default();
    player.refresh_now_playing(&reloaded, false);
    let deadline = Instant::now() + Duration::from_secs(2);
    while !reloaded.lock().loaded {
        assert!(rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).is_ok(), "重新加载超时");
    }
    let n = reloaded.lock();
    assert!(n.lyrics.as_ref().unwrap().synced);
    assert_eq!(n.lyric_source, Some(airplay3::lyrics::LyricSource::File(path)));
}

#[test]
fn automatic_download_heals_mismatched_dance_cache_and_skips_short_sfx() {
    let f = Fixture::with_results(serde_json::json!([
        {
            "id": "dance",
            "title": "红山果",
            "artist": "安与骑兵",
            "album": "在线热搜广场舞系列1",
            "lrc": "[00:00.000]安与骑兵 - 红山果 (广场舞版)\n[00:12.000]加速第一句\n[03:13.700]加速尾句"
        },
        {
            "id": "orig",
            "title": "红山果",
            "artist": "安与骑兵",
            "album": "安与骑兵",
            "lrc": "[00:18.010]一朵花 一棵树\n[00:21.964]一座房子 一条路\n[04:07.200]原版尾句"
        },
        {
            "id": "taunt",
            "title": "嘲讽",
            "artist": "浩歌",
            "lrc": "[00:00.000] 作曲 : 浩歌\n[00:01.000] 编曲 : 浩歌\n[99:00.00] 纯音乐，请欣赏"
        }
    ]));

    // 1) 旧缓存里存着误下载的 193.7s 广场舞版，播放 278.6s 原版时应自动重新获取 247.2s 原版覆盖
    let lyr_dir = DataDirs { root: f.root.clone() }.lyric_dir();
    std::fs::create_dir_all(&lyr_dir).unwrap();
    let cached_path = lyr_dir.join("安与骑兵 - 红山果.lrc");
    std::fs::write(
        &cached_path,
        "[re:LrcAPI]\n[ar:安与骑兵]\n[ti:红山果]\n[00:00.000]安与骑兵 - 红山果 (广场舞版)\n[03:13.700]加速尾句\n",
    )
    .unwrap();

    let mut song = f.track("无内嵌同步歌词");
    song.title = "红山果".into();
    song.artist = "安与骑兵".into();
    song.album = "安与骑兵".into();
    song.duration = 278.6;
    song.lyric_path = Some(cached_path.clone());

    let mut sfx = Track {
        path: f.root.join("sfx.wav"),
        title: "死亡嘲讽1".into(),
        duration: 2.6,
        ..Default::default()
    };
    std::fs::copy(&song.path, &sfx.path).unwrap();
    let sfx_cached = lyr_dir.join("死亡嘲讽1.lrc");
    std::fs::write(&sfx_cached, "[ti:嘲讽]\n[ar:浩歌]\n[re:LrcAPI]\n[00:00.000] 作曲 : 浩歌\n[99:00.00] 纯音乐，请欣赏\n").unwrap();
    sfx.lyric_path = Some(sfx_cached);

    let mut lib = Library::default();
    let song_id = lib.upsert(song);
    let sfx_id = lib.upsert(sfx);
    let (tx, rx) = mpsc::channel();
    let player = Player::new(DataDirs { root: f.root.clone() }, f.settings.clone(), lib, Arc::new(move || { let _ = tx.send(()); }));

    player.core.lock().queue.current = Some(song_id);
    let now: SharedNow = Default::default();
    player.refresh_now_playing(&now, true);
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if now.lock().lyrics.as_ref().is_some_and(|l| l.lines.iter().any(|x| x.text.contains("原版尾句"))) {
            break;
        }
        if rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).is_err() {
            break;
        }
    }
    let healed = std::fs::read_to_string(&cached_path).unwrap();
    assert!(healed.contains("原版尾句") && !healed.contains("广场舞版"), "应自动替换为原版歌词: {healed}");

    // 2) 短音效既不展示错配的纯音乐占位，也不会重新去网上配别的歌
    player.core.lock().queue.current = Some(sfx_id);
    player.refresh_now_playing(&now, true);
    let deadline = Instant::now() + Duration::from_secs(1);
    while !now.lock().loaded {
        if rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).is_err() {
            break;
        }
    }
    assert!(now.lock().lyrics.is_none(), "短音效不应挂载纯音乐占位或误配其它歌曲");
}
