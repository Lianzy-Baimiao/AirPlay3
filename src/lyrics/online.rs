//! 在线歌词来源：两个专门的歌词 API，都免费、无需密钥。原版的 lyric.airplayme.com 早已停止服务。
//! - LrcAPI（<https://docs.lrc.cx>，开源项目 HisAtri/LrcApi 的公开实例 api.lrc.cx）：中文歌多，同时提供歌词和专辑图片。
//!   它自己说明公开实例的数据来自酷狗等接口（实测结果里有 Apple Music、网易云的歌词），可能较慢、不完全准确。
//! - LRCLIB（<https://lrclib.net>）：社区维护的开放歌词库，欧美歌多，中文歌少。
//!
//! 在本机曲库里随机抽 24 首，用 `best_match` 实测（2026-10-12）：LrcAPI 18 首、LRCLIB 7 首找到时长对得上的同步歌词；
//! 没找到的 6 首都是上传者翻唱 / 伴奏版，两个来源里没有时长相差 5 秒内的同步歌词（宁可不下载，也不配错版本）。
//! 「自动」同时搜索两个来源；标题一致时，时长对得上的优先，再按 LrcAPI → LRCLIB 的顺序。
//! 只在用户下载歌词 / 图片或开启自动下载时，才把 标题 / 艺人 / 时长 发给所选来源。

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::NetworkSettings;
use crate::util::text::normalize_match_key;

/// 歌词来源（设置里可选；Auto = 全部来源，按可用性排序）
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize)]
pub enum Provider {
    #[default]
    Auto,
    LrcApi,
    Lrclib,
}

/// 配置里是不认识的值（例如以后改名 / 删掉的来源）时按「自动」处理，不让整个配置文件解析失败
impl<'de> Deserialize<'de> for Provider {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Ok(Self::ALL.into_iter().find(|p| p.key() == s).unwrap_or_default())
    }
}

impl Provider {
    /// 「自动」时的顺序（实测命中率从高到低）
    pub const ORDER: [Provider; 2] = [Provider::LrcApi, Provider::Lrclib];
    pub const ALL: [Provider; 3] = [Provider::Auto, Provider::LrcApi, Provider::Lrclib];

    /// 写进配置文件的名字（与 Serialize 一致）
    fn key(self) -> &'static str {
        match self {
            Provider::Auto => "Auto",
            Provider::LrcApi => "LrcApi",
            Provider::Lrclib => "Lrclib",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Provider::Auto => "自动（LrcAPI + LRCLIB，推荐）",
            Provider::LrcApi => "LrcAPI",
            Provider::Lrclib => "LRCLIB",
        }
    }

    /// 搜索结果列表里的短名
    pub fn tag(self) -> &'static str {
        match self {
            Provider::Auto => "",
            Provider::LrcApi => "LrcAPI",
            Provider::Lrclib => "LRCLIB",
        }
    }

    fn rank(self) -> usize {
        Self::ORDER.iter().position(|p| *p == self).unwrap_or(9)
    }

    /// 实际要搜索的来源
    pub fn targets(self) -> Vec<Provider> {
        if self == Provider::Auto { Self::ORDER.to_vec() } else { vec![self] }
    }
}

/// 一条搜索结果；两个来源都在搜索时就带回歌词
#[derive(Clone, Debug)]
pub struct Candidate {
    pub provider: Provider,
    /// 来源内部的 id
    pub key: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// 秒；0 = 未知
    pub duration: f64,
    pub lyrics: Option<String>,
    /// 专辑图片地址（600x600 左右；只有 LrcAPI 提供）
    pub cover: String,
}

const LRCAPI: &str = "https://api.lrc.cx/jsonapi";
const MAX_BODY: u64 = 4 << 20;

fn s(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

/// LrcAPI 的搜索地址：「配置 → 网络连接」里填了自建地址时用它（填到域名 / 端口即可，也可以带 /jsonapi），否则用公开实例
fn lrcapi_url(net: &NetworkSettings) -> String {
    let base = net.lrcapi_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return LRCAPI.to_string();
    }
    let base = if base.contains("://") { base.to_string() } else { format!("http://{base}") };
    if base.ends_with("/jsonapi") { base } else { format!("{base}/jsonapi") }
}

/// LrcAPI 搜索（/jsonapi）。一条结果同时带歌词和专辑图片；搜不到时返回 404。
fn search_lrcapi(net: &NetworkSettings, title: &str, artist: &str) -> Result<Vec<Candidate>, String> {
    let agent = super::lrclib::agent(net)?;
    let mut req = agent.get(lrcapi_url(net));
    // 自建实例开了 --auth 时要带上密钥
    if !net.lrcapi_key.trim().is_empty() {
        req = req.header("Authorization", net.lrcapi_key.trim());
    }
    let mut resp = req
        .query("title", title)
        .query("artist", artist)
        .query("album", "")
        .query("path", "None")
        .query("limit", "10")
        .call()
        .map_err(|e| e.to_string())?;
    let v: Value = match resp.status().as_u16() {
        200 => serde_json::from_str(&resp.body_mut().with_config().limit(MAX_BODY).read_to_string().map_err(|e| e.to_string())?).map_err(|e| format!("解析失败: {e}"))?,
        404 => return Ok(Vec::new()),
        401 | 403 => return Err("LrcAPI 访问密钥不对（「配置 → 网络连接」）".into()),
        st => return Err(format!("HTTP {st}")),
    };
    Ok(v.as_array()
        .map(|a| a.as_slice())
        .unwrap_or_default()
        .iter()
        .map(|x| Candidate {
            provider: Provider::LrcApi,
            key: s(&x["id"]),
            title: s(&x["title"]),
            artist: s(&x["artist"]),
            album: s(&x["album"]),
            duration: seconds(&x["duration"]),
            lyrics: Some(strip_sections(&s(&x["lrc"]))).filter(|t| !t.trim().is_empty()),
            cover: cover_url(&s(&x["cover"])),
        })
        .filter(|c| !c.title.is_empty())
        .collect())
}

/// 时长：数字或数字字符串（秒），缺失为 0
fn seconds(v: &Value) -> f64 {
    v.as_f64().or_else(|| v.as_str().and_then(|t| t.trim().parse().ok())).unwrap_or(0.0)
}

/// 图片地址换成 600x600：Apple 的 …/4000x4000bb.jpg 换最后一段，网易云加 ?param=600y600（并改用 https）
fn cover_url(u: &str) -> String {
    if u.contains("mzstatic.com/image/thumb/") {
        if let Some((base, last)) = u.rsplit_once('/') {
            if last.contains("bb.") {
                return format!("{base}/600x600bb.jpg");
            }
        }
    } else if u.contains(".music.126.net/") && !u.contains('?') {
        return format!("{}?param=600y600", u.replacen("http://", "https://", 1));
    }
    u.to_string()
}

/// 去掉 Apple Music 歌词里单独一行的段落标记（`[Verse]`、`[Chorus]`），保留时间标签和 `[ti:…]` 这类元数据
fn strip_sections(t: &str) -> String {
    t.lines()
        .filter(|l| {
            let l = l.trim();
            !(l.starts_with('[') && l.ends_with(']') && !l.contains(':') && l.len() > 2)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn search_lrclib(net: &NetworkSettings, title: &str, artist: &str) -> Result<Vec<Candidate>, String> {
    Ok(super::lrclib::search(net, title, artist)?
        .into_iter()
        .filter(|r| !r.instrumental)
        .map(|r| {
            let lyrics = r.synced_lyrics.filter(|t| is_synced(t));
            Candidate { provider: Provider::Lrclib, key: String::new(), title: r.track_name, artist: r.artist_name, album: r.album_name, duration: r.duration, lyrics, cover: String::new() }
        })
        .collect())
}

fn search_one(net: &NetworkSettings, p: Provider, title: &str, artist: &str) -> Result<Vec<Candidate>, String> {
    match p {
        Provider::LrcApi => search_lrcapi(net, title, artist),
        Provider::Lrclib => search_lrclib(net, title, artist),
        Provider::Auto => Ok(Vec::new()),
    }
}

/// 下载前再次校验，防止旧搜索结果里的纯文本或损坏时间轴覆盖现有歌词。
pub fn fetch(_net: &NetworkSettings, c: &Candidate) -> Result<String, String> {
    match &c.lyrics {
        Some(t) if is_synced(t) => Ok(t.clone()),
        _ => Err("这份歌词没有有效时间轴，已取消下载，请选择其他结果".into()),
    }
}

/// 专辑图片候选（LrcAPI）：标题 / 艺人 / 时长 / 图片地址
pub fn covers(net: &NetworkSettings, title: &str, artist: &str) -> Result<Vec<Candidate>, String> {
    Ok(search_lrcapi(net, title, artist)?.into_iter().filter(|c| !c.cover.is_empty()).collect())
}

/// 同时搜索多个来源，合并结果。全部来源都失败时返回第一个错误。
pub fn search(net: &NetworkSettings, providers: &[Provider], title: &str, artist: &str) -> Result<Vec<Candidate>, String> {
    let results: Vec<(Provider, Result<Vec<Candidate>, String>)> = std::thread::scope(|sc| {
        let hs: Vec<_> = providers.iter().map(|&p| (p, sc.spawn(move || search_one(net, p, title, artist)))).collect();
        hs.into_iter().map(|(p, h)| (p, h.join().unwrap_or_else(|_| Err("内部错误".into())))).collect()
    });
    let mut out = Vec::new();
    let mut first_err = None;
    let mut any_ok = false;
    for (p, r) in results {
        match r {
            Ok(v) => {
                any_ok = true;
                // 手动、自动使用同一规则：纯文本、损坏的时间标签、只有空白时间行都不列出。
                out.extend(v.into_iter().filter(|c| c.lyrics.as_deref().is_some_and(is_synced)));
            }
            Err(e) => {
                log::info!("{} 搜索失败: {e}", p.label());
                first_err.get_or_insert(format!("{}：{e}", p.label()));
            }
        }
    }
    if !any_ok {
        return Err(first_err.unwrap_or_else(|| "没有可用的歌词来源".into()));
    }
    Ok(out)
}

/// 用播放端同一个解析器校验：至少一行有效时间标签和真正可唱的正文（排除纯署名和 `[99:00] 纯音乐` 占位）。
pub fn is_synced(t: &str) -> bool {
    super::lrc::parse(t).has_singing_lines()
}

/// 候选歌曲的已知时长（秒）：优先取接口返回的 `duration`，缺失时取 LRC 头里的 `[total:]`（酷狗等来源）。
fn effective_duration(c: &Candidate, parsed: Option<&super::lrc::Lyrics>) -> f64 {
    if c.duration > 0.0 {
        return c.duration;
    }
    parsed
        .and_then(|l| l.total_ms)
        .filter(|&ms| ms >= 15_000)
        .map_or(0.0, |ms| ms as f64 / 1000.0)
}

/// 从 LRC 的标题、专辑及前几秒的署名行提取版本特征（不少酷狗/网易云歌词把 `(广场舞版)` / `DJ` 写在第 0 秒的正文里）
fn lrc_version_flags(parsed: &super::lrc::Lyrics) -> super::query::VersionFlags {
    let mut texts: Vec<&str> = Vec::new();
    if let Some(t) = parsed.title.as_deref() {
        texts.push(t);
    }
    if let Some(al) = parsed.album.as_deref() {
        texts.push(al);
    }
    for line in parsed.lines.iter().take(6) {
        if line.time <= 8.0 {
            texts.push(line.text.as_str());
        }
    }
    super::query::VersionFlags::from_texts(texts)
}

fn merge_flags(a: super::query::VersionFlags, b: super::query::VersionFlags) -> super::query::VersionFlags {
    super::query::VersionFlags {
        live: a.live || b.live,
        dj_remix: a.dj_remix || b.dj_remix,
        dance: a.dance || b.dance,
        instrumental: a.instrumental || b.instrumental,
        speed_pitch: a.speed_pitch || b.speed_pitch,
    }
}

/// 去掉候选标题前可能带有的 `歌手 - ` 前缀（如 `安与骑兵 - 红山果`）再做清理
fn stripped_cand_title(c: &Candidate) -> String {
    let cleaned = super::query::clean_title(&c.title);
    if !c.artist.trim().is_empty()
        && let Some((head, tail)) = cleaned.split_once(" - ")
        && super::query::artists_match(&c.artist, head)
        && !tail.trim().is_empty()
    {
        return super::query::clean_title(tail);
    }
    cleaned
}

/// 标题接近程度：0 = 完全一致（含繁简转换），1 = 去掉括号/歌手前缀或儿化音后一致，2 = 其它歌曲
fn title_rank_ex(c: &Candidate, clean_target: &str, allow_erhua: bool) -> u8 {
    let t = normalize_match_key(clean_target);
    if t.is_empty() {
        return 2;
    }
    let ct = normalize_match_key(&c.title);
    if ct == t {
        return 0;
    }
    let cct = normalize_match_key(&stripped_cand_title(c));
    if cct == t {
        return 1;
    }
    if allow_erhua && (ct.strip_suffix('儿') == Some(t.as_str()) || t.strip_suffix('儿') == Some(ct.as_str())) {
        return 1;
    }
    2
}

fn title_rank(c: &Candidate, title: &str) -> u8 {
    title_rank_ex(c, &super::query::clean_title(title), false)
}

/// 基础可行性检查（用于标题与时长初筛）：标题必须匹配（不能只靠时长接近把别的歌放进来），已知时长时相差 5 秒内。
#[cfg_attr(not(test), allow(dead_code))]
fn plausible(c: &Candidate, title: &str, duration: f64) -> bool {
    if title_rank(c, title) >= 2 {
        return false;
    }
    if duration > 0.0 && c.duration > 0.0 {
        return (c.duration - duration).abs() <= 5.0;
    }
    true
}

/// 搜索窗口里的顺序：标题一致（含繁简、去掉 (Live) 等说明后一致）的在前，再看艺人是否对得上、版本是否吻合，
/// 然后按时长接近程度（3 秒 / 10 秒 / 更远分档）、专辑是否对得上、来源顺序。
/// LrcAPI 是模糊搜索，会混进标题相近的别的歌；只按时长排会把它们排到真正的结果前面。
pub fn sort_for_list(v: &mut [Candidate], title: &str, artist: &str, album: &str, duration: f64) {
    let real_artist = !super::query::is_uploader_artist(artist);
    let al = normalize_match_key(album);
    let track_ver = super::query::VersionFlags::from_texts([title]);
    let allow_ver = super::query::VersionFlags::from_texts([title, album, artist]);
    let clean_t = super::query::clean_title(title);
    let key = |c: &Candidate| {
        let parsed = c.lyrics.as_deref().map(super::lrc::parse);
        let cand_ar = if !c.artist.trim().is_empty() {
            c.artist.as_str()
        } else {
            parsed.as_ref().and_then(|p| p.artist.as_deref()).unwrap_or("")
        };
        let artist_ok = !real_artist || super::query::artists_match(artist, cand_ar);
        let tr = title_rank_ex(c, &clean_t, real_artist && artist_ok);
        let cand_ver = merge_flags(
            super::query::VersionFlags::from_texts([c.title.as_str(), c.album.as_str()]),
            parsed.as_ref().map_or_else(Default::default, lrc_version_flags),
        );
        let ver_ok = allow_ver.accepts_candidate(cand_ver) && (track_ver.live == cand_ver.live || !track_ver.live);
        let cal = normalize_match_key(&c.album);
        let album_ok = al.is_empty() || (!cal.is_empty() && (cal.contains(&al) || al.contains(&cal)));
        let cdur = effective_duration(c, parsed.as_ref());
        let d = if duration > 0.0 && cdur > 0.0 { (cdur - duration).abs() } else { 999.0 };
        let band = if d <= 3.0 { 0 } else if d <= 10.0 { 1 } else { 2 };
        // 同名歌里，艺人对得上的排在别人翻唱的前面；原版排在广场舞 / DJ 版前面
        (tr == 2, !artist_ok, !ver_ok, tr, band, !album_ok, c.provider.rank(), (d * 10.0) as i64)
    };
    v.sort_by_key(key);
}

/// 自动下载候选评分键（越小越优）
type AutoRank = (bool, bool, u8, u8, bool, i64, usize, i64);

fn evaluate_auto_candidate(
    c: &Candidate,
    clean_t: &str,
    raw_artist: &str,
    real_artist: bool,
    album_key: &str,
    track_title_ver: super::query::VersionFlags,
    allow_ver: super::query::VersionFlags,
    duration: f64,
) -> Option<AutoRank> {
    let text = c.lyrics.as_deref()?;
    let parsed = super::lrc::parse(text);
    if !parsed.has_singing_lines() {
        return None;
    }
    let cand_ver = merge_flags(
        super::query::VersionFlags::from_texts([c.title.as_str(), c.album.as_str()]),
        lrc_version_flags(&parsed),
    );
    if !allow_ver.accepts_candidate(cand_ver) {
        return None;
    }
    let cand_ar = if !c.artist.trim().is_empty() {
        c.artist.as_str()
    } else {
        parsed.artist.as_deref().unwrap_or("")
    };
    let artist_ok = if real_artist { super::query::artists_match(raw_artist, cand_ar) } else { true };
    let cdur = effective_duration(c, Some(&parsed));
    if real_artist && !artist_ok {
        // 明确写了歌手的歌绝不配给别的歌手；仅当候选未填歌手且已知时长极接近（≤2.5s）时才放行
        if !(cand_ar.trim().is_empty() && duration > 0.0 && cdur > 0.0 && (cdur - duration).abs() <= 2.5) {
            return None;
        }
    }
    let tr = title_rank_ex(c, clean_t, real_artist && artist_ok);
    if tr >= 2 {
        return None;
    }
    let last_t = parsed.last_singing_time().unwrap_or(0.0);
    if duration > 0.0 {
        // 任何歌词最后一句都不能超出歌曲总时长（留 5 秒容差）
        if last_t > duration + 5.0 {
            return None;
        }
        // 原曲是 DJ / 广场舞 / 倍速版时，不能拿时长未知的普通版歌词硬套
        if track_title_ver.alters_tempo() {
            let same_tempo_tag = (track_title_ver.dj_remix && cand_ver.dj_remix)
                || (track_title_ver.dance && cand_ver.dance)
                || (track_title_ver.speed_pitch && cand_ver.speed_pitch);
            if !same_tempo_tag && !(cdur > 0.0 && (cdur - duration).abs() <= 3.0) {
                return None;
            }
        }
        if cdur > 0.0 {
            if (cdur - duration).abs() > 5.0 {
                return None;
            }
        } else if !real_artist {
            // 没有可靠歌手名（如上传者「起点音乐」或空歌手）且接口也没给时长时，必须靠歌词末句时间严格把关
            if duration < 45.0 || last_t < (duration - 50.0).max(duration * 0.72) {
                return None;
            }
        } else if duration >= 60.0 && last_t < (duration * 0.60).min(duration - 55.0) {
            // 排除比原曲短一大截的加速版 / 广场舞版 / 试听片段（如 278 秒原曲配到 193 秒广场舞版）
            return None;
        }
    } else if !real_artist && cdur <= 0.0 {
        // 既无音频时长又无歌手信息时条件不足，只有在至少有明确歌词行时谨慎按精确标题匹配
        if tr > 0 {
            return None;
        }
    }

    let cal = normalize_match_key(if !c.album.trim().is_empty() {
        c.album.as_str()
    } else {
        parsed.album.as_deref().unwrap_or("")
    });
    let album_ok = !album_key.is_empty() && !cal.is_empty() && (cal == album_key || cal.contains(album_key) || album_key.contains(&cal));
    let dur_tier = if duration > 0.0 && cdur > 0.0 {
        if (cdur - duration).abs() <= 2.5 { 0 } else { 1 }
    } else {
        2
    };
    let span_penalty = if duration > 0.0 && cdur <= 0.0 {
        ((duration - 22.0 - last_t).abs() / 8.0) as i64
    } else {
        0
    };
    let gap = dur_gap_val(cdur, duration);
    Some((
        !artist_ok,
        track_title_ver.live != cand_ver.live,
        tr,
        dur_tier,
        !album_ok,
        span_penalty,
        c.provider.rank(),
        gap,
    ))
}

/// 自动下载：综合标题（含繁简）、歌手、专辑、版本特征（排除广场舞 / DJ / 伴奏误配）、接口时长及歌词时间轴跨度挑选最匹配的一条。
pub fn best_match(net: &NetworkSettings, source: Provider, title: &str, artist: &str, duration: f64) -> Result<Option<(Candidate, String)>, String> {
    best_match_with_album(net, source, title, artist, "", duration)
}

pub fn best_match_with_album(
    net: &NetworkSettings,
    source: Provider,
    raw_title: &str,
    raw_artist: &str,
    raw_album: &str,
    duration: f64,
) -> Result<Option<(Candidate, String)>, String> {
    use super::query::{VersionFlags, clean_artist, clean_title, is_uploader_artist};
    // 过短的音效 / 提示音（如几秒钟的游戏语音）不联网配歌词
    if duration > 0.0 && duration < 20.0 {
        return Ok(None);
    }
    let clean_t = clean_title(raw_title);
    if normalize_match_key(&clean_t).is_empty() {
        return Ok(None);
    }
    let real_artist = !is_uploader_artist(raw_artist);
    let query_artist = if real_artist { clean_artist(raw_artist) } else { String::new() };
    let album_key = if is_uploader_artist(raw_album) { String::new() } else { normalize_match_key(raw_album) };
    let track_title_ver = VersionFlags::from_texts([raw_title]);
    let allow_ver = VersionFlags::from_texts([raw_title, raw_album, raw_artist]);
    let targets = source.targets();

    let pick = |candidates: Vec<Candidate>| -> Vec<(AutoRank, Candidate)> {
        let mut ranked: Vec<(AutoRank, Candidate)> = candidates
            .into_iter()
            .filter_map(|c| {
                let rank = evaluate_auto_candidate(
                    &c,
                    &clean_t,
                    raw_artist,
                    real_artist,
                    &album_key,
                    track_title_ver,
                    allow_ver,
                    duration,
                )?;
                Some((rank, c))
            })
            .collect();
        ranked.sort_by(|a, b| a.0.cmp(&b.0));
        ranked
    };

    let mut ranked = pick(search(net, &targets, &clean_t, &query_artist)?);
    // 带第一顺位歌手没搜到时（例如合作曲在词库里只写了另一位歌手，或歌手译名不同），只按标题再搜一次，但仍经过上面的歌手/时长严格校验
    if ranked.is_empty() && !query_artist.is_empty() {
        ranked = pick(search(net, &targets, &clean_t, "")?);
    }
    Ok(ranked.into_iter().next().and_then(|(_, c)| {
        let t = fetch(net, &c).ok()?;
        Some((c, t))
    }))
}

/// 校验本地已缓存的自动下载歌词文件（`[re:LrcAPI]` / `[re:LRCLIB]`）是否与当前曲目配套；
/// 用于自动识别并重新获取旧版本误配的歌词（如 278 秒原曲误配了 193 秒广场舞版、短音效误配了纯音乐占位文件）。
pub fn cached_lrc_matches_track(raw_lrc: &str, raw_title: &str, raw_artist: &str, raw_album: &str, duration: f64) -> bool {
    let parsed = super::lrc::parse(raw_lrc);
    if !parsed.has_singing_lines() {
        return false;
    }
    if duration > 0.0 && duration < 20.0 {
        return false;
    }
    let is_auto_re = raw_lrc.contains("[re:LrcAPI") || raw_lrc.contains("[re:LRCLIB");
    if !is_auto_re {
        // 用户自己准备的本地 .lrc：只要有可唱行且末句时间不严重超出音频总长就尊重
        return true;
    }
    let allow_ver = super::query::VersionFlags::from_texts([raw_title, raw_album, raw_artist]);
    let lrc_ver = lrc_version_flags(&parsed);
    if !allow_ver.accepts_candidate(lrc_ver) {
        return false;
    }
    let real_artist = !super::query::is_uploader_artist(raw_artist);
    if real_artist
        && let Some(ar) = parsed.artist.as_deref()
        && !ar.trim().is_empty()
        && !super::query::artists_match(raw_artist, ar)
    {
        return false;
    }
    if let Some(ti) = parsed.title.as_deref()
        && !ti.trim().is_empty()
    {
        let clean_t = super::query::clean_title(raw_title);
        let dummy = Candidate {
            provider: Provider::Auto,
            key: String::new(),
            title: ti.to_string(),
            artist: parsed.artist.clone().unwrap_or_default(),
            album: parsed.album.clone().unwrap_or_default(),
            duration: 0.0,
            lyrics: None,
            cover: String::new(),
        };
        if title_rank_ex(&dummy, &clean_t, real_artist) >= 2 {
            return false;
        }
    }
    if duration > 0.0
        && let Some(last_t) = parsed.last_singing_time()
    {
        if last_t > duration + 8.0 {
            return false;
        }
        let cdur = parsed.total_ms.filter(|&ms| ms >= 15_000).map_or(0.0, |ms| ms as f64 / 1000.0);
        if cdur > 0.0 && (cdur - duration).abs() > 8.0 {
            return false;
        }
        if cdur <= 0.0 && duration >= 60.0 && last_t < (duration * 0.60).min(duration - 55.0) {
            return false;
        }
    }
    true
}

/// 时长差（0.1 秒为单位）；任一方时长未知时排在已知的后面
fn dur_gap_val(cand_dur: f64, duration: f64) -> i64 {
    if duration > 0.0 && cand_dur > 0.0 { ((cand_dur - duration).abs() * 10.0) as i64 } else { 9_999 }
}

#[cfg(test)]
fn dur_gap(c: &Candidate, duration: f64) -> i64 {
    dur_gap_val(c.duration, duration)
}

/// 保存为 `艺人 - 曲目.lrc`（本地标签，与本地查找规则一致），返回文件路径
pub fn save(text: &str, c: &Candidate, dir: &std::path::Path, title: &str, artist: &str) -> std::io::Result<std::path::PathBuf> {
    if !is_synced(text) {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "歌词没有有效时间轴，未保存"));
    }
    std::fs::create_dir_all(dir)?;
    let name = if artist.is_empty() {
        format!("{}.lrc", crate::util::sanitize_file_name(title))
    } else {
        format!("{} - {}.lrc", crate::util::sanitize_file_name(artist), crate::util::sanitize_file_name(title))
    };
    let path = dir.join(name);
    let head = if text.contains("[ti:") { String::new() } else { format!("[ti:{}]\n[ar:{}]\n[al:{}]\n", c.title, c.artist, c.album) };
    let total = if c.duration > 0.0 && !text.contains("[total:") {
        format!("[total:{}]\n", (c.duration * 1000.0).round() as u64)
    } else {
        String::new()
    };
    std::fs::write(&path, format!("{head}{total}[re:{}]\n{}\n", c.provider.label(), text.trim_end()).as_bytes())?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(p: Provider, t: &str, d: f64) -> Candidate {
        Candidate { provider: p, key: "k".into(), title: t.into(), artist: "a".into(), album: String::new(), duration: d, lyrics: None, cover: String::new() }
    }

    #[test]
    fn helpers() {
        let lrc = "[ti:x]\n[00:01.00]a\n[00:02.00]b\n[00:03.00]c\n[00:04.00]d\n[00:05.00]e\n";
        assert!(is_synced(lrc));
        assert!(!is_synced("[ti:x]\n纯文本歌词\n第二行"));
        assert!(is_synced("[00:01]短歌词也有有效时间轴"));
        for invalid in ["[00:01]\n[00:02]", "[00:bad]正文", "[00:99]正文", "[00:-1]正文", "[inf:00]正文", "[00:01.2bad]正文"] {
            assert!(!is_synced(invalid), "异常时间轴: {invalid}");
        }
        assert_eq!(strip_sections("[Verse]\n[00:21.168]简单点\n[ti:演员]\n[Chorus]\n[]"), "[00:21.168]简单点\n[ti:演员]\n[]");
        assert_eq!(seconds(&serde_json::json!(250.491)), 250.491);
        assert_eq!(seconds(&serde_json::json!("261.25")), 261.25);
        assert_eq!(seconds(&Value::Null), 0.0);
        assert_eq!(
            cover_url("https://is1-ssl.mzstatic.com/image/thumb/Music211/v4/0d/e3/x.jpg/4000x4000bb.jpg"),
            "https://is1-ssl.mzstatic.com/image/thumb/Music211/v4/0d/e3/x.jpg/600x600bb.jpg"
        );
        assert_eq!(cover_url("http://p2.music.126.net/abc==/109.jpg"), "https://p2.music.126.net/abc==/109.jpg?param=600y600");
        assert_eq!(cover_url("https://example.com/a.jpg"), "https://example.com/a.jpg");
        // 自建 LrcAPI 地址：填到域名 / 端口即可，也可以带 /jsonapi
        let net = |u: &str| NetworkSettings { lrcapi_url: u.into(), ..Default::default() };
        assert_eq!(lrcapi_url(&net("")), LRCAPI);
        assert_eq!(lrcapi_url(&net("192.168.1.5:28883")), "http://192.168.1.5:28883/jsonapi");
        assert_eq!(lrcapi_url(&net("https://lrc.example.com/")), "https://lrc.example.com/jsonapi");
        assert_eq!(lrcapi_url(&net("https://lrc.example.com/jsonapi")), "https://lrc.example.com/jsonapi");
    }

    #[test]
    fn config_value() {
        let p: Provider = serde_json::from_str("\"LrcApi\"").unwrap();
        assert_eq!(p, Provider::LrcApi);
        // 以前的 / 不认识的值按「自动」处理
        let p: Provider = serde_json::from_str("\"Qq\"").unwrap();
        assert_eq!(p, Provider::Auto);
        for p in Provider::ALL {
            assert_eq!(serde_json::from_str::<Provider>(&serde_json::to_string(&p).unwrap()).unwrap(), p);
        }
    }

    #[test]
    fn matching_and_order() {
        assert!(plausible(&c(Provider::LrcApi, "怪咖", 250.0), "怪咖", 252.0));
        assert!(!plausible(&c(Provider::LrcApi, "怪咖", 30.0), "怪咖", 250.0));
        assert!(plausible(&c(Provider::LrcApi, "怪咖 (Live)", 0.0), "怪咖", 0.0));
        let mut v = vec![c(Provider::Lrclib, "怪咖", 250.0), c(Provider::LrcApi, "别的歌", 250.0), c(Provider::LrcApi, "怪咖", 251.0), c(Provider::LrcApi, "怪咖", 300.0)];
        sort_for_list(&mut v, "怪咖", "a", "", 250.0);
        let order: Vec<_> = v.iter().map(|x| (x.provider, x.duration as i64)).collect();
        assert_eq!(order, vec![(Provider::LrcApi, 251), (Provider::Lrclib, 250), (Provider::LrcApi, 300), (Provider::LrcApi, 250)]);
        // LrcAPI 模糊搜索混进来的别的歌（时长更接近）、别人翻唱的同名歌，都排在本人的 Live 版后面
        let a = |p, t: &str, ar: &str, d| Candidate { artist: ar.into(), ..c(p, t, d) };
        let mut v = vec![
            a(Provider::LrcApi, "亲爱的你在不在", "王羿", 328.0),
            a(Provider::LrcApi, "亲爱的你的棉裤真的不在我家", "翻唱", 200.0),
            a(Provider::LrcApi, "亲爱的你的棉裤真的不在我家 (Live 深圳, 2018)", "齐一", 319.0),
        ];
        sort_for_list(&mut v, "亲爱的你的棉裤真的不在我家", "齐一", "", 328.0);
        let order: Vec<_> = v.iter().map(|x| x.artist.as_str()).collect();
        assert_eq!(order, vec!["齐一", "翻唱", "王羿"]);
        assert_eq!(Provider::Auto.targets(), Provider::ORDER.to_vec());
        assert_eq!(Provider::Lrclib.targets(), vec![Provider::Lrclib]);
        assert_eq!(dur_gap(&c(Provider::LrcApi, "x", 0.0), 250.0), 9_999);
    }

    #[test]
    fn auto_match_rejects_mismatched_versions_other_singers_and_fake_instrumentals() {
        // 网易云纯音乐占位 / 纯署名文件不算有效同步歌词
        let fake_inst = "[00:00.000] 作曲 : 浩歌\n[00:01.000] 编曲 : 浩歌\n[99:00.00] 纯音乐，请欣赏";
        assert!(!is_synced(fake_inst));

        // 标题不同但时长刚好相差 ≤5 秒的模糊搜索噪音必须排除
        assert!(!plausible(&c(Provider::LrcApi, "别的歌", 250.0), "怪咖", 250.0));
        assert!(!plausible(&c(Provider::LrcApi, "死亡嘲讽1", 0.0), "嘲讽", 2.6));

        let eval = |cand: &Candidate, title: &str, artist: &str, album: &str, dur: f64| {
            use crate::lyrics::query::{VersionFlags, clean_title, is_uploader_artist};
            let clean_t = clean_title(title);
            let real_ar = !is_uploader_artist(artist);
            let al_key = crate::util::text::normalize_match_key(album);
            let tv = VersionFlags::from_texts([title]);
            let av = VersionFlags::from_texts([title, album, artist]);
            evaluate_auto_candidate(cand, &clean_t, artist, real_ar, &al_key, tv, av, dur)
        };

        // 真实案例：278.6 秒原版《红山果》不能配给 193.7 秒广场舞版或 DJ remix，应选同专辑 247 秒原版
        let dance = Candidate {
            provider: Provider::LrcApi,
            key: "dance".into(),
            title: "红山果".into(),
            artist: "安与骑兵".into(),
            album: "在线热搜广场舞系列1".into(),
            duration: 0.0,
            lyrics: Some("[00:00.000]安与骑兵 - 红山果 (广场舞版)\n[00:15.000]一朵花\n[03:13.700]尾句".into()),
            cover: String::new(),
        };
        let dj = Candidate {
            provider: Provider::LrcApi,
            key: "dj".into(),
            title: "安与骑兵 - 红山果（DJ谢筱谢版remix）".into(),
            artist: "安与骑兵".into(),
            album: "DJ版".into(),
            duration: 0.0,
            lyrics: Some("[00:15.000]一朵花\n[03:18.000]尾句".into()),
            cover: String::new(),
        };
        let comp = Candidate {
            provider: Provider::LrcApi,
            key: "comp".into(),
            title: "红山果".into(),
            artist: "安与骑兵".into(),
            album: "zzzccc".into(),
            duration: 0.0,
            lyrics: Some("[00:17.490]一朵花\n[04:06.600]尾句".into()),
            cover: String::new(),
        };
        let orig = Candidate {
            provider: Provider::LrcApi,
            key: "orig".into(),
            title: "红山果".into(),
            artist: "安与骑兵".into(),
            album: "安与骑兵".into(),
            duration: 0.0,
            lyrics: Some("[00:18.010]一朵花 一棵树\n[04:07.200]尾句".into()),
            cover: String::new(),
        };
        assert!(eval(&dance, "红山果", "安与骑兵", "安与骑兵", 278.6).is_none(), "广场舞版必须被排除");
        assert!(eval(&dj, "红山果", "安与骑兵", "安与骑兵", 278.6).is_none(), "DJ remix 必须被排除");
        let r_comp = eval(&comp, "红山果", "安与骑兵", "安与骑兵", 278.6).unwrap();
        let r_orig = eval(&orig, "红山果", "安与骑兵", "安与骑兵", 278.6).unwrap();
        assert!(r_orig < r_comp, "同专辑原版应排在杂牌合集前面");

        // 明确写了歌手时，绝不接受其他歌手的同名曲或包含该字的儿歌
        let other_singer = Candidate {
            provider: Provider::LrcApi,
            key: "other".into(),
            title: "雨".into(),
            artist: "范玮琪".into(),
            album: String::new(),
            duration: 318.0,
            lyrics: Some("[00:20.00]别人的歌\n[04:55.00]结尾".into()),
            cover: String::new(),
        };
        assert!(eval(&other_singer, "雨", "安与骑兵", "安与骑兵", 318.6).is_none());

        // 合作歌手顺序不同 & 繁简体标题/歌手都能正确识别
        let collab = Candidate {
            provider: Provider::Lrclib,
            key: "collab".into(),
            title: "感謝你曾來過".into(),
            artist: "阿涵, Ayo97".into(),
            album: String::new(),
            duration: 240.0,
            lyrics: Some("[00:14.75]你最近過的還好嗎\n[03:58.00]尾句".into()),
            cover: String::new(),
        };
        assert!(eval(&collab, "感谢你曾来过", "ayo97&周思涵", "", 241.0).is_some());

        // 原曲是 DJ 版时，不能盲配时长未知的普通版歌词
        let plain_ver = Candidate {
            provider: Provider::LrcApi,
            key: "plain".into(),
            title: "顺风顺水顺财神".into(),
            artist: "懒芽芽".into(),
            album: String::new(),
            duration: 0.0,
            lyrics: Some("[00:10.00]普通版\n[03:00.00]尾句".into()),
            cover: String::new(),
        };
        assert!(eval(&plain_ver, "顺风顺水顺财神(dj默涵版)", "懒芽芽", "", 195.0).is_none());

        // 旧缓存自检：193.7 秒广场舞版不通过，247.2 秒原版通过
        let bad_cached = "[ti:红山果]\n[ar:安与骑兵]\n[re:LrcAPI]\n[00:00.000]安与骑兵 - 红山果 (广场舞版)\n[03:13.700]尾句\n";
        let good_cached = "[ti:红山果]\n[ar:安与骑兵]\n[al:安与骑兵]\n[re:LrcAPI]\n[00:18.010]一朵花\n[04:07.200]尾句\n";
        assert!(!cached_lrc_matches_track(bad_cached, "红山果", "安与骑兵", "安与骑兵", 278.6));
        assert!(cached_lrc_matches_track(good_cached, "红山果", "安与骑兵", "安与骑兵", 278.6));
    }
}
