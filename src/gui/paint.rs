//! 由界面状态构造各面板的绘制模型。

use super::app::{App, Pane};
use super::canvas::Canvas;
use super::panels::{bar, cover, eq, playlist};
use crate::util::fmt_time;

impl App {
    pub fn paint(&mut self, pane: Pane, c: &mut Canvas) {
        if pane == Pane::List {
            return self.paint_list(c);
        }
        let (title, artist, album, cover_img, lines, lyric_offset_ms) = {
            let n = self.now.lock();
            let lines: Vec<String> = n.lyrics.as_ref().map_or(Vec::new(), |l| l.lines.iter().map(|x| x.text.clone()).collect());
            (n.title.clone(), n.artist.clone(), n.album.clone(), n.cover.as_ref().map(|c| (c.rgba.clone(), c.size)), lines, n.lyric_offset_ms)
        };
        let cov = cover_img.as_ref().map(|(px, s)| (px.as_slice(), s[0] as u32, s[1] as u32));
        let ui = &self.ui;
        let s = &ui.snap;
        match pane {
            Pane::Bar => {
                let m = bar::BarModel {
                    cover: cov,
                    title: if s.current.is_some() || s.radio.is_some() { &title } else { "" },
                    artist: &artist,
                    playing: s.playing,
                    pos: s.pos,
                    dur: s.dur,
                    volume: s.volume,
                    muted: s.muted,
                    mode: s.mode,
                    topmost: s.topmost,
                    show_lyric: s.show[0],
                    show_list: s.show[2],
                    show_eq: s.show[1],
                    hover: ui.bar_hover,
                    hot: ui.bar_hot,
                    slogan: ui.slogan,
                };
                bar::paint(c, &m);
            }
            Pane::Cover => {
                let (brightness, show_cover, show_lyric) = {
                    let ls = &self.player.core.lock().settings.lyrics;
                    (ls.bg_brightness, ls.show_cover, ls.show_lyric)
                };
                let preview = match ui.drag {
                    super::state::Drag::Lyric(d) if d.valid(self) => d.preview,
                    _ => None,
                };
                let label = preview.map(|t| t.label());
                let m = cover::CoverModel {
                    cover: if show_cover { cov } else { None },
                    title: &title,
                    artist: &artist,
                    album: &album,
                    active: s.current.is_some() || s.radio.is_some(),
                    lines: &lines,
                    current: preview.map(|t| t.index).or(ui.lyric_idx),
                    current_progress: if preview.is_some() { 1.0 } else { ui.lyric_prog },
                    captions: if ui.caption.notice { &[] } else { &ui.caption.paras },
                    lyric_mode: ui.lyric_mode,
                    info: ui.info,
                    strip_hover: ui.strip_hover[1],
                    status: label.as_deref().or_else(|| ui.cover_status.as_ref().map(|(s, _)| s.as_str())),
                    brightness,
                    lyric_offset_ms,
                    can_offset: s.current.is_some() && !lines.is_empty(),
                    can_download: s.current.is_some(),
                    hot: ui.cover_hot,
                    hide_toolbar: preview.is_some(),
                    karaoke: preview.is_none(),
                    show_cover,
                    show_lyric,
                };
                cover::paint(c, &m);
            }
            Pane::Eq => {
                let m = eq::EqModel {
                    enabled: s.eq_enabled,
                    preamp: s.eq_preamp,
                    bands: s.eq_bands,
                    preset: &s.eq_preset,
                    hot_button: ui.eq_hot,
                    strip_hover: ui.strip_hover[2],
                };
                eq::paint(c, &m);
            }
            Pane::List => unreachable!(),
        }
        if pane != Pane::Bar {
            super::panels::frame::seal_bottom_corners(c, false);
        }
    }

    fn paint_list(&mut self, c: &mut Canvas) {
        if self.ui.list.radio && self.radio_enabled() {
            return self.paint_radio_list(c);
        }
        self.ui.list.radio = false;
        let radio_tabs = self.radio_enabled().then_some(false);
        self.refresh_list();
        let caret = self.caret_on();
        self.ui.list.caret_drawn = caret;
        let tabs = self.music_lists();
        let full_tab_w = playlist::tab_width(tabs.iter().map(|(_, name)| name.as_str()), c.w);
        let (auto_hide, display) = {
            let g = self.player.core.lock();
            let ls = &g.settings.list;
            (ls.auto_hide_sidebar, playlist::DisplayOpts::from(ls))
        };
        let tab_w = if auto_hide && !self.ui.list.sidebar_peek { 0 } else { full_tab_w };
        let lay = playlist::Layout::with_tabs(self.sizes.list, tab_w);
        let l = &mut self.ui.list;
        if std::mem::take(&mut l.reveal_tab) {
            if let Some(i) = tabs.iter().position(|(id, _)| Some(*id) == l.list) {
                l.tab_scroll = lay.reveal_tab(i, l.tab_scroll, tabs.len());
            }
        }
        l.tab_scroll = l.tab_scroll.clamp(0, lay.max_tab_scroll(tabs.len()));
        l.scroll = l.scroll.clamp(0, lay.max_scroll(l.ids.len()));
        let ui = &self.ui;
        let l = &ui.list;
        let first = (l.scroll / playlist::ROW_H).max(0) as usize;
        let n_vis = (playlist::Layout::of(self.sizes.list).rows.h / playlist::ROW_H + 2) as usize;
        let g = self.player.core.lock();
        let data: Vec<(String, String, String, String, bool, bool)> = l.ids[first.min(l.ids.len())..(first + n_vis).min(l.ids.len())]
            .iter()
            .map(|id| {
                let t = g.lib.track(*id);
                (
                    t.map_or(String::new(), |t| t.display_title()),
                    t.map_or(String::new(), |t| t.display_artist().to_string()),
                    t.map_or(String::new(), |t| t.display_album().to_string()),
                    t.map_or(String::new(), |t| fmt_time(t.duration)),
                    ui.snap.current == Some(*id),
                    l.selected.contains(id),
                )
            })
            .collect();
        drop(g);
        let rows: Vec<playlist::Row> =
            data.iter().map(|(t, a, al, d, p, s)| playlist::Row { title: t, artist: a, album: al, duration: d, playing: *p, selected: *s }).collect();
        let tab_refs: Vec<(&str, bool)> = tabs.iter().map(|(id, name)| (name.as_str(), Some(*id) == l.list)).collect();
        let footer = format!("{} / {}", l.ids.len(), fmt_time(l.total_duration));
        let m = playlist::PlaylistModel {
            tabs: &tab_refs,
            rows: &rows,
            first,
            scroll: l.scroll,
            thumb_scroll: l.thumb_scroll(),
            total_rows: l.ids.len(),
            hover_row: l.hover,
            hot_tool: l.hot_tool,
            footer: &footer,
            search: &l.search,
            search_focus: l.search_focus,
            strip_hover: ui.strip_hover[3],
            thumb_hot: l.thumb_hot,
            strip_tabs: radio_tabs,
            paste_hot: false,
            radio_empty: false,
            tab_w,
            tab_scroll: l.tab_scroll,
            search_hover: l.search_hover,
            search_hint_t: l.search_hint_t,
            search_box_t: l.search_box_t,
            caret_on: caret,
            display,
        };
        playlist::paint(c, &m);
        super::panels::frame::seal_bottom_corners(c, false);
        self.place_caret();
    }
}
