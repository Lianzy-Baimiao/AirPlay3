//! 拖动只改变预览，松手时才提交一次跳转。两个歌词窗口使用相同的选句规则。
use super::app::App;
use crate::library::TrackId;
use crate::util::fmt_time;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LyricDrag {
    track: TrackId,
    token: u64,
    revision: u64,
    origin: i32,
    start_y: i32,
    step: i32,
    pub preview: Option<Target>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Target {
    pub index: usize,
    pub time: f64,
}

impl Target {
    pub fn label(self) -> String {
        format!("{}   松开跳转", fmt_time(self.time))
    }
}

impl App {
    pub(super) fn lyric_drag(&self, y: i32, step: i32) -> Option<LyricDrag> {
        let s = &self.ui.snap;
        let track = s.current?;
        let n = self.now.lock();
        if s.stopped || s.radio.is_some() || s.dur <= 0. || !s.dur.is_finite() || n.track != Some(track) {
            return None;
        }
        let l = n.lyrics.as_ref()?;
        if !l.synced || l.lines.iter().all(|line| line.text.is_empty()) {
            return None;
        }
        Some(LyricDrag {
            track, token: s.token, revision: n.rev,
            origin: n.lyric_index(s.pos).unwrap_or(0) as i32,
            start_y: y, step: step.max(1), preview: None,
        })
    }
}

impl LyricDrag {
    pub fn valid(&self, app: &App) -> bool {
        let s = &app.ui.snap;
        let n = app.now.lock();
        s.token == self.token && s.current == Some(self.track) && !s.stopped && s.radio.is_none()
            && n.track == s.current && n.rev == self.revision
    }

    pub fn update(&mut self, app: &App, y: i32) {
        self.preview = None;
        let delta = ((self.start_y - y) as f32 / self.step as f32).round() as i32;
        if delta == 0 || !self.valid(app) { return; }
        let n = app.now.lock();
        let Some(l) = n.lyrics.as_ref() else { return };
        let offset = (l.offset_ms as f64 + n.lyric_offset_ms as f64) / 1000.;
        let duration = app.ui.snap.dur;
        let count = l.lines.partition_point(|line| line.time - offset < duration);
        if count == 0 { return; }
        let index = (self.origin + delta).clamp(0, count as i32 - 1) as usize;
        // 空白时间标记是间奏，优先选择拖动方向上的下一句。
        let forward = (index..count).find(|&i| !l.lines[i].text.is_empty());
        let back = (0..=index).rev().find(|&i| !l.lines[i].text.is_empty());
        let target = if delta > 0 { forward.or(back) } else { back.or(forward) };
        if let Some(i) = target {
            self.preview = Some(Target { index: i, time: (l.lines[i].time - offset).max(0.) });
        }
    }

    pub fn finish(mut self, app: &App, y: i32) {
        self.update(app, y);
        if let Some(t) = self.preview && app.player.engine.position().0 == self.token {
            app.player.seek(t.time);
        }
    }
}
