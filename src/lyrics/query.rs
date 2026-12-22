//! 在线搜索歌词前清理标题 / 艺人。
//!
//! 本地曲库的标签经常带着版本说明和来源水印，例如 `体面 (Live)`、`漂洋过海来看你【六倍音质】`、
//! `亲爱的你的棉裤真的不在我家[music.migu.cn]`、`陈楚生/王赫野`。原样发给 LRCLIB 基本搜不到，
//! 所以只在拼查询参数时清理；保存文件、本地匹配仍使用原始标签。

/// 成对的括号：其中的内容整段去掉
const OPEN: &[char] = &['(', '（', '[', '【', '〔', '〖', '{', '｛', '「', '『'];
const CLOSE: &[char] = &[')', '）', ']', '】', '〕', '〗', '}', '｝', '」', '』'];

/// ` - ` 之后出现这些词时视为版本说明（`我的热爱 - 伴奏`、`xxx - Live`）
const VERSION_WORDS: &[&str] = &[
    "伴奏", "live", "现场", "remix", "dj", "翻唱", "cover", "纯音乐", "instrumental", "karaoke", "伴唱", "吉他版", "钢琴版", "加速版", "降调", "升调",
    "女声版", "男声版", "完整版", "片段", "试听", "铃声", "remaster",
];

/// 去掉括号及其中内容；全被括住（如 `(Intro)`）时保留原文
fn strip_brackets(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut depth = 0usize;
    for c in s.chars() {
        if OPEN.contains(&c) {
            depth += 1;
        } else if CLOSE.contains(&c) {
            depth = depth.saturating_sub(1);
        } else if depth == 0 {
            out.push(c);
        }
    }
    let t = squash(&out);
    if t.is_empty() { squash(s) } else { t }
}

/// 合并连续空白、去掉首尾空白和多余的分隔符
fn squash(s: &str) -> String {
    let joined = s.split_whitespace().collect::<Vec<_>>().join(" ");
    joined.trim_matches(|c: char| c.is_whitespace() || matches!(c, '-' | '_' | '·' | '•' | '|' | ',' | '，')).to_string()
}

/// 去掉开头的曲目编号：`1081.爱情转移`、`01 - 晴天`、`3、七里香`
fn strip_track_no(s: &str) -> &str {
    let digits = s.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 || digits > 4 {
        return s;
    }
    let rest = s[digits..].trim_start_matches(' ');
    let mut it = rest.chars();
    match it.next() {
        Some('.' | '．' | '、' | '-' | '_') => {
            let r = it.as_str().trim_start();
            if r.is_empty() { s } else { r }
        }
        _ => s,
    }
}

/// 标题：去括号说明、曲目编号、`.mp3` 之类残留、结尾的 ` - 伴奏` 版本说明
pub fn clean_title(raw: &str) -> String {
    let s = strip_brackets(raw);
    let s = strip_track_no(&s).replace('_', " ");
    let mut s = squash(&s);
    // ` - ` 后面是版本说明时截掉（`Sekiro - Enemy alerted sound effect` 这种正常标题不动）
    if let Some(i) = s.rfind(" - ") {
        let tail = s[i + 3..].to_lowercase();
        if VERSION_WORDS.iter().any(|w| tail.contains(w)) && !s[..i].trim().is_empty() {
            s.truncate(i);
            s = squash(&s);
        }
    }
    if s.is_empty() { squash(raw) } else { s }
}

/// 艺人：去掉水印，多位艺人只取第一位（LRCLIB 的艺人名通常只有主唱）
pub fn clean_artist(raw: &str) -> String {
    let s = strip_brackets(raw);
    let lower = s.to_lowercase();
    let mut cut = s.len();
    for sep in [" feat.", " feat ", " ft.", " featuring "] {
        if let Some(i) = lower.find(sep) {
            cut = cut.min(i);
        }
    }
    // 小写后字节位置可能变化（极少数字符），不在字符边界上时不截
    if !s.is_char_boundary(cut) {
        cut = s.len();
    }
    let s = &s[..cut];
    let first = s.split(['/', '／', '、', '&', '＆', ',', '，', ';', '；', '|']).map(str::trim).find(|p| !p.is_empty()).unwrap_or("");
    let t = squash(first);
    if t.is_empty() { squash(s) } else { t }
}

/// 版本特征标记：用于避免原版音频误配到 DJ / 广场舞 / 伴奏 / 倍速版，或反之。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VersionFlags {
    pub live: bool,
    pub dj_remix: bool,
    pub dance: bool,
    pub instrumental: bool,
    pub speed_pitch: bool,
}

impl VersionFlags {
    pub fn from_texts<'a>(texts: impl IntoIterator<Item = &'a str>) -> Self {
        let mut f = Self::default();
        for raw in texts {
            if raw.trim().is_empty() {
                continue;
            }
            let s = crate::util::text::to_simplified(raw).to_lowercase();
            if has_word(&s, "live") || s.contains("现场") || s.contains("演唱会") || s.contains("音乐会") {
                f.live = true;
            }
            if has_word(&s, "dj") || has_word(&s, "remix") || s.contains("慢摇") || s.contains("串烧") || s.contains("夜店") || s.contains("蹦迪") {
                f.dj_remix = true;
            }
            if s.contains("广场舞") {
                f.dance = true;
            }
            if s.contains("伴奏") || s.contains("纯音乐") || s.contains("伴唱") || has_word(&s, "instrumental") || has_word(&s, "karaoke") || s.contains("消音") {
                f.instrumental = true;
            }
            if s.contains("加速") || s.contains("慢速") || s.contains("降调") || s.contains("升调") || s.contains("0.8x") || s.contains("0.9x") || s.contains("1.1x") || s.contains("1.2x") || s.contains("1.3x") || s.contains("倍速") {
                f.speed_pitch = true;
            }
        }
        f
    }

    /// 候选版本是否与原曲兼容：原曲未标注广场舞 / DJ / 伴奏 / 倍速时，绝不接受这些改编速版本。
    pub fn accepts_candidate(self, cand: Self) -> bool {
        if !self.instrumental && cand.instrumental {
            return false;
        }
        if !self.dance && cand.dance {
            return false;
        }
        if !self.dj_remix && cand.dj_remix {
            return false;
        }
        if !self.speed_pitch && cand.speed_pitch {
            return false;
        }
        true
    }

    /// 原曲本身是会改变节奏/编曲的特殊版本（DJ / 广场舞 / 倍速）：不能盲配时长未知的普通版歌词。
    pub fn alters_tempo(self) -> bool {
        self.dj_remix || self.dance || self.speed_pitch
    }
}

fn has_word(s: &str, word: &str) -> bool {
    for (idx, _) in s.match_indices(word) {
        let prev_alpha = s[..idx].chars().next_back().is_some_and(|c| c.is_ascii_alphabetic());
        let next_alpha = s[idx + word.len()..].chars().next().is_some_and(|c| c.is_ascii_alphabetic());
        if !prev_alpha && !next_alpha {
            return true;
        }
    }
    false
}

/// 识别「起点音乐」「群星」「未知歌手」及带网址/音质宣传语的上传者伪艺人标签
pub fn is_uploader_artist(raw: &str) -> bool {
    let t = raw.trim();
    if t.is_empty() {
        return true;
    }
    let s = crate::util::text::to_simplified(t).to_lowercase();
    let k = crate::util::text::normalize_key(&s);
    if matches!(
        k.as_str(),
        "" | "未知" | "未知歌手" | "未知艺人" | "未知艺术家" | "群星" | "网络歌手" | "佚名" | "variousartists" | "various" | "unknown" | "unknownartist" | "va"
    ) {
        return true;
    }
    ["起点音乐", "六倍音质", "无损音乐", "车载音乐", "试音碟", "精选集", "发烧女声", "发烧男声", "www.", ".com", ".cn", ".net"]
        .iter()
        .any(|w| s.contains(w))
}

/// 拆分多位合作艺人并转成繁简归一键，便于比较 `陈楚生/王赫野` 与 `王赫野, 陈楚生`、`ayo97&周思涵` 与 `阿涵, Ayo97`
pub fn artist_keys(raw: &str) -> Vec<String> {
    let s = strip_brackets(raw);
    let mut normalized = s.clone();
    for sep in [" feat.", " feat ", " ft.", " featuring ", " FEAT.", " Feat."] {
        normalized = normalized.replace(sep, "/");
    }
    normalized
        .split(['/', '／', '、', '&', '＆', ',', '，', ';', '；', '|'])
        .map(crate::util::text::normalize_match_key)
        .filter(|k| !k.is_empty())
        .collect()
}

/// 判断曲目艺人与候选艺人是否匹配（任一合作艺人对上或互相包含且长度合理即视为匹配）
pub fn artists_match(track_artist: &str, cand_artist: &str) -> bool {
    let ta = artist_keys(track_artist);
    let ca = artist_keys(cand_artist);
    if ta.is_empty() || ca.is_empty() {
        return false;
    }
    ta.iter().any(|a| {
        ca.iter().any(|b| {
            a == b
                || (a.chars().count() >= 2 && b.contains(a.as_str()))
                || (b.chars().count() >= 2 && a.contains(b.as_str()))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_from_real_library() {
        assert_eq!(clean_title("体面 (Live)"), "体面");
        assert_eq!(clean_title("不如回家喝自来水 (Live版)"), "不如回家喝自来水");
        assert_eq!(clean_title("我很好（吉他版）"), "我很好");
        assert_eq!(clean_title("给你呀（又名：for ya）"), "给你呀");
        assert_eq!(clean_title("齐天 (Cover : 大冢爱)"), "齐天");
        assert_eq!(clean_title("亲爱的你的棉裤真的不在我家[music.migu.cn]"), "亲爱的你的棉裤真的不在我家");
        assert_eq!(clean_title("1081.爱情转移【六倍音质】"), "爱情转移");
        assert_eq!(clean_title("漂洋过海来看你【六倍音质】"), "漂洋过海来看你");
        assert_eq!(clean_title("我的热爱  - 伴奏【六倍音质】"), "我的热爱");
        assert_eq!(clean_title("三千世界鸦杀(翻唱)"), "三千世界鸦杀");
        assert_eq!(clean_title("暮色回响 (电影《默杀》推广曲)"), "暮色回响");
    }

    #[test]
    fn titles_left_alone() {
        assert_eq!(clean_title("晴天"), "晴天");
        assert_eq!(clean_title("(Intro)"), "(Intro)");
        assert_eq!(clean_title("1987我不知道会遇见你"), "1987我不知道会遇见你");
        assert_eq!(clean_title("99 Problems"), "99 Problems");
        assert_eq!(clean_title("Sekiro - Enemy alerted sound effect"), "Sekiro - Enemy alerted sound effect");
        assert_eq!(clean_title("we don't talk anymore"), "we don't talk anymore");
        assert_eq!(clean_title("如果我们在余生相遇·巨蟹座"), "如果我们在余生相遇·巨蟹座");
    }

    #[test]
    fn artists() {
        assert_eq!(clean_artist("陈楚生/王赫野"), "陈楚生");
        assert_eq!(clean_artist("齐一[music.migu.cn]"), "齐一");
        assert_eq!(clean_artist("charlie puth&selena gomez"), "charlie puth");
        assert_eq!(clean_artist("6诗人&酱子"), "6诗人");
        assert_eq!(clean_artist("周杰伦 feat. 杨瑞代"), "周杰伦");
        assert_eq!(clean_artist("于文文"), "于文文");
        assert_eq!(clean_artist(""), "");
    }
}
