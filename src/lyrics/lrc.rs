//! LRC 歌词解析：多时间标签、`[offset:]`、`[ar:]/[ti:]`、同时间戳的翻译行、逐字时间标签。

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// 秒
    pub time: f64,
    pub text: String,
    /// 同一时间戳的第二行（通常是翻译）
    pub trans: Option<String>,
    /// 增强 LRC 的时间节点：(距句首的秒数，正文中的 UTF-8 字节边界)。
    pub(crate) beats: Vec<(f64, usize)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lyrics {
    pub lines: Vec<Line>,
    /// `[offset:]`，毫秒，正值表示歌词提前
    pub offset_ms: i64,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    /// `[total:]`，毫秒（酷狗等来源在 JSON 缺时长时写在 LRC 头里）
    pub total_ms: Option<u64>,
    /// 是否带时间轴（否则是纯文本歌词，只能静态显示）
    pub synced: bool,
}

/// 解析 `mm:ss.xx` / `mm:ss:xx` / `mm:ss`。
fn parse_time(tag: &str) -> Option<f64> {
    let (m, rest) = tag.split_once(':')?;
    let m: f64 = m.trim().parse().ok().filter(|v: &f64| v.is_finite() && *v >= 0.0 && v.fract() == 0.0)?;
    let (s, frac) = match rest.find(['.', ':']) {
        Some(i) => (&rest[..i], &rest[i + 1..]),
        None => (rest, ""),
    };
    let s: f64 = s.trim().parse().ok().filter(|v: &f64| v.is_finite() && (0.0..60.0).contains(v) && v.fract() == 0.0)?;
    let frac = if frac.is_empty() { 0.0 } else {
        let digits: String = frac.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() || digits.len() != frac.len() { return None; }
        digits.parse::<f64>().ok()? / 10f64.powi(digits.len() as i32)
    };
    let time = m * 60.0 + s + frac;
    time.is_finite().then_some(time)
}

/// 时间节点与显示文字分开保存。同一位置的两个不同时间表示停顿。
fn parse_line(s: &str, time: f64) -> Line {
    let mut out = String::with_capacity(s.len());
    let mut beats = Vec::new();
    let mut rest = s;
    while let Some(i) = rest.find(['<', '[']) {
        let close = if rest[i..].starts_with('<') { '>' } else { ']' };
        match rest[i..].find(close).and_then(|j| parse_time(&rest[i + 1..i + j]).map(|t| (j, t))) {
            Some((j, t)) => {
                out.push_str(&rest[..i]);
                beats.push((t - time, out.len()));
                rest = &rest[i + j + 1..];
            }
            _ => {
                out.push_str(&rest[..=i]);
                rest = &rest[i + 1..];
            }
        }
    }
    out.push_str(rest);
    timed_line(time, out, beats)
}

fn timed_line(time: f64, out: String, mut beats: Vec<(f64, usize)>) -> Line {
    let leading = out.len() - out.trim_start().len();
    let text = out.trim().to_string();
    if beats.first().is_some_and(|b| b.0 < 0.) || beats.windows(2).any(|p| p[1].0 < p[0].0) {
        beats.clear();
    }
    for (_, byte) in &mut beats {
        *byte = byte.saturating_sub(leading).min(text.len());
    }
    Line { time, text, trans: None, beats }
}

/// 纯文本 YRC：[句起点,时长](词起点,时长,标记)词…，起点均为绝对毫秒。
fn parse_yrc(s: &str) -> Option<Line> {
    let (head, body) = s.strip_prefix('[')?.split_once(']')?;
    let (start, length) = head.split_once(',')?;
    let start = start.parse::<u32>().ok()?;
    let length = length.parse::<u32>().ok()?;
    let mut text = String::new();
    let mut beats = Vec::new();
    let mut end = 0;
    let mut rest = body;
    while let Some(open) = rest.find('(') {
        let Some((tag, tail)) = rest[open + 1..].split_once(')') else { break };
        let marker = || {
            let mut fields = tag.split(',');
            let at = fields.next()?.parse::<u32>().ok()?.checked_sub(start)?;
            let dur = fields.next()?.parse::<u32>().ok()?;
            fields.next()?.parse::<u32>().ok()?;
            (fields.next().is_none()).then_some((at, dur))
        };
        let Some((at, dur)) = marker() else {
            text.push_str(&rest[..=open]);
            rest = &rest[open + 1..];
            continue;
        };
        text.push_str(&rest[..open]);
        if !beats.is_empty() && end < at {
            beats.push((end as f64 / 1000., text.len()));
        }
        beats.push((at as f64 / 1000., text.len()));
        end = at.checked_add(dur)?;
        rest = tail;
    }
    if beats.is_empty() { return None; }
    text.push_str(rest);
    beats.push((end.min(length) as f64 / 1000., text.len()));
    Some(timed_line(start as f64 / 1000., text, beats))
}

pub fn parse(text: &str) -> Lyrics {
    let mut lyr = Lyrics::default();
    let mut timed = Vec::new();
    let mut plain = Vec::new();
    for raw in text.lines() {
        let mut line = raw.trim().trim_start_matches('\u{feff}');
        if let Some(yrc) = parse_yrc(line) {
            timed.push(yrc);
            continue;
        }
        let mut times = Vec::new();
        let mut had_meta = false;
        while line.starts_with('[') {
            let Some(end) = line.find(']') else { break };
            let tag = &line[1..end];
            if let Some(t) = parse_time(tag) {
                times.push(t);
            } else if let Some((k, v)) = tag.split_once(':') {
                had_meta = true;
                let v = v.trim();
                match k.trim().to_ascii_lowercase().as_str() {
                    "offset" => lyr.offset_ms = v.parse().unwrap_or(0),
                    "ti" if !v.is_empty() => lyr.title = Some(v.to_string()),
                    "ar" if !v.is_empty() => lyr.artist = Some(v.to_string()),
                    "al" if !v.is_empty() => lyr.album = Some(v.to_string()),
                    "total" => lyr.total_ms = v.parse::<u64>().ok().filter(|&ms| ms > 0),
                    _ => {}
                }
            } else {
                break;
            }
            line = line[end + 1..].trim_start();
        }
        if times.is_empty() {
            if !had_meta && !line.is_empty() {
                plain.push(parse_line(line, 0.));
            }
            continue;
        }
        let body = parse_line(line, times[0]);
        timed.extend(times.into_iter().map(|time| Line { time, ..body.clone() }));
    }
    if timed.is_empty() {
        lyr.lines = plain;
        return lyr;
    }
    lyr.synced = true;
    timed.sort_by(|a, b| a.time.total_cmp(&b.time));
    for line in timed {
        match lyr.lines.last_mut() {
            Some(last) if (last.time - line.time).abs() < 0.001 => {
                if last.text.is_empty() {
                    *last = line;
                } else if last.trans.is_none() && !line.text.is_empty() {
                    last.trans = Some(line.text);
                }
            }
            _ => lyr.lines.push(line),
        }
    }
    lyr
}

impl Lyrics {
    /// 是否是制作人员署名或「纯音乐请欣赏」占位行（不能算作真正的歌词正文）
    pub fn is_meta_or_instrumental_line(text: &str) -> bool {
        let t = text.trim();
        if t.is_empty() {
            return true;
        }
        let s = crate::util::text::to_simplified(t).to_lowercase();
        if ["纯音乐，请欣赏", "纯音乐,请欣赏", "纯音乐 请欣赏", "此歌曲为没有填词的纯音乐", "纯音乐无歌词", "instrumental"]
            .iter()
            .any(|p| s.contains(p))
        {
            return true;
        }
        const CREDITS: &[&str] = &[
            "作词", "作曲", "编曲", "词:", "词：", "曲:", "曲：", "制作人", "演唱:", "演唱：", "原唱:", "原唱：",
            "混音", "母带", "录音", "监制", "统筹", "出品", "和声", "吉他:", "吉他：", "弦乐", "op:", "sp:",
        ];
        if let Some((head, _)) = s.split_once([':', '：']) {
            let h = head.trim();
            if h.chars().count() <= 8 && CREDITS.iter().any(|k| h == k.trim_end_matches([':', '：'])) {
                return true;
            }
        }
        false
    }

    /// 含有至少一行真正可唱的同步歌词（排除 `[99:00] 纯音乐` 和纯署名文件）
    pub fn has_singing_lines(&self) -> bool {
        self.synced
            && self.lines.iter().any(|l| {
                l.time.is_finite() && (0.0..3600.0).contains(&l.time) && !Self::is_meta_or_instrumental_line(&l.text)
            })
    }

    /// 最后一句有效歌词的时间（秒，已扣减 `[offset:]`，忽略 `>= 3600s` 的纯音乐占位时间戳）
    pub fn last_singing_time(&self) -> Option<f64> {
        let off = self.offset_ms as f64 / 1000.0;
        self.lines
            .iter()
            .rev()
            .find(|l| l.time.is_finite() && (0.0..3600.0).contains(&l.time) && !l.text.trim().is_empty())
            .map(|l| (l.time - off).max(0.0))
    }

    /// 给定播放时间（秒，已含用户偏移）返回当前行下标。
    pub fn index_at(&self, t: f64) -> Option<usize> {
        if !self.synced {
            return None;
        }
        let t = t + self.offset_ms as f64 / 1000.0;
        let n = self.lines.partition_point(|l| l.time <= t);
        n.checked_sub(1)
    }

    /// 当前行内的进度 0..1（用于卡拉 OK 式渐变）。
    pub fn progress_at(&self, idx: usize, t: f64) -> f32 {
        self.progress_with(idx, t, |s| s.chars().count() as f32)
    }

    /// 当前行用于长句横滚的 0..1 进度：逐字歌词按精确音节推进；普通 LRC 若遇长间奏按正常语速封顶，避免尾字迟迟滚不到头。
    pub(crate) fn scroll_progress(&self, idx: usize, t: f64, width: impl Fn(&str) -> f32) -> f32 {
        let Some(line) = self.lines.get(idx) else { return 0. };
        let at = t + self.offset_ms as f64 / 1000. - line.time;
        let end = self.lines.get(idx + 1).map(|l| l.time - line.time);
        let beats = &line.beats;
        if beats.is_empty() || line.text.is_empty() || end.is_some_and(|e| beats.last().unwrap().0 > e + 0.001) {
            let chars = line.text.chars().count().max(1) as f64;
            let est = (chars * 0.34).clamp(2.5, 10.5);
            let dur = end.map_or(est, |e| if e > est + 4.0 { est } else { e }).max(0.2);
            return (at / dur).clamp(0., 1.) as f32;
        }
        self.progress_with(idx, t, width)
    }

    /// 只在相邻两个时间节点之间插值；桌面歌词用实际字宽，兼容中英文混排。
    pub(crate) fn progress_with(&self, idx: usize, t: f64, width: impl Fn(&str) -> f32) -> f32 {
        let Some(line) = self.lines.get(idx) else { return 0. };
        let at = t + self.offset_ms as f64 / 1000. - line.time;
        let end = self.lines.get(idx + 1).map(|l| l.time - line.time);
        let beats = &line.beats;
        let duration = end.unwrap_or(5.);
        if beats.is_empty() || line.text.is_empty() || end.is_some_and(|e| beats.last().unwrap().0 > e + 0.001) {
            return (at / duration.max(0.001)).clamp(0., 1.) as f32;
        }
        let i = beats.partition_point(|b| b.0 <= at);
        let (start, a) = if i == 0 { (0., 0) } else { beats[i - 1] };
        if a == line.text.len() { return 1.; }
        let (stop, b) = beats.get(i).copied().unwrap_or_else(|| {
            (end.unwrap_or_else(|| if start >= 5. { start + 1. } else { 5. }), line.text.len())
        });
        let fraction = ((at - start) / (stop - start).max(0.001)).clamp(0., 1.) as f32;
        let total = width(&line.text).max(1.);
        let left = width(&line.text[..a]);
        let right = width(&line.text[..b]);
        ((left + (right - left) * fraction) / total).clamp(0., 1.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_lrc() {
        let src = "[ti:晴天]\n[ar:周杰伦]\n[offset:500]\n[00:01.00][00:10.50]故事的小黄花\n\
                   [00:05.123]从出生那年<00:05.50>就飘着\n[00:05.123]Translation\n[01:02:50]帧格式\n[00:20.00]\n";
        let l = parse(src);
        assert!(l.synced);
        assert_eq!(l.title.as_deref(), Some("晴天"));
        assert_eq!(l.offset_ms, 500);
        let times: Vec<f64> = l.lines.iter().map(|x| x.time).collect();
        assert_eq!(times, vec![1.0, 5.123, 10.5, 20.0, 62.5]);
        assert_eq!(l.lines[1].text, "从出生那年就飘着");
        assert_eq!(l.lines[1].trans.as_deref(), Some("Translation"));
        assert_eq!(l.lines[3].text, "");
        // offset 500ms：0.6s 时已到第一行
        assert_eq!(l.index_at(0.4), None);
        assert_eq!(l.index_at(0.6), Some(0));
        assert_eq!(l.index_at(100.0), Some(4));
    }

    #[test]
    fn word_timing_follows_syllables_and_silence() {
        let l = parse("[offset:500]\n[00:01][00:11]<00:01.1>快<00:01.3>慢<00:03><00:04>停<00:05>\n[00:01]Translation\n[00:08]间奏");
        assert_eq!(l.lines[0].trans.as_deref(), Some("Translation"));
        for (t, p) in [(1.05, 0.), (1.2, 1./6.), (1.3, 1./3.), (3.5, 2./3.), (4.5, 5./6.), (6., 1.)] {
            for (idx, shift) in [(0, 0.), (2, 10.)] {
                assert!((l.progress_at(idx, t + shift - 0.5) - p).abs() < 0.001, "{t}");
            }
        }
    }

    #[test]
    fn word_timing_falls_back_at_missing_or_invalid_tags() {
        let l = parse("[00:01]你[00:02]好\n[00:05]快<00:08>慢<00:07>\n[00:09]普通歌词");
        assert_eq!(l.progress_at(0, 2.), 0.5);
        assert_eq!(l.progress_at(0, 3.5), 0.75);
        assert_eq!(l.progress_at(1, 6.), 0.25);
        assert_eq!(l.progress_at(2, 10.), 0.2);
    }

    #[test]
    fn yrc_pause_and_mixed_width() {
        let l = parse("[1000,3000](1000,200,0)i(1800,1200,0)慢(3000,1000,0)走\n[00:01]译文");
        assert_eq!(l.lines[0].text, "i慢走");
        assert_eq!(l.lines[0].trans.as_deref(), Some("译文"));
        let p = |t| l.progress_with(0, t, |s| s.chars().map(|c| if c.is_ascii() { 1. } else { 2. }).sum());
        for (t, expected) in [(1.1, 0.1), (1.6, 0.2), (2.4, 0.4), (3., 0.6), (4., 1.)] {
            assert!((p(t) - expected).abs() < 0.001);
        }
    }

    #[test]
    fn plain_text() {
        let l = parse("第一行\n\n第二行 [不是时间]\n");
        assert!(!l.synced);
        assert_eq!(l.lines.len(), 2);
        assert_eq!(l.lines[1].text, "第二行 [不是时间]");
        assert_eq!(l.index_at(3.0), None);
    }
}
