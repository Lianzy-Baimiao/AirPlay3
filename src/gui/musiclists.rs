//! 本地播放列表的显示、选择与管理。绘制和点击共用同一份分栏顺序。

use std::time::Instant;

use super::app::{App, Pane};
use super::menu::{Act, Item, item};
use super::panels::playlist::{Layout, ROW_H};
use crate::library::{Library, ListId, ListKind};
use crate::player::Source;

/// 歌曲和左侧歌单共用一条时间曲线，按实际经过的时间推进。
#[derive(Clone, Copy)]
pub(super) struct LocateScroll {
    pub started: Instant,
    duration: f32,
    from: i32,
    to: i32,
    skip: i32,
    pub thumb_scroll: i32,
    tab_from: i32,
    tab_to: i32,
}

pub(super) fn visible_lists(lib: &Library, selected: Option<ListId>) -> Vec<(ListId, String)> {
    lib.lists.iter()
        .filter(|l| matches!(l.kind, ListKind::Audition | ListKind::User) || !l.tracks.is_empty() || selected == Some(l.id))
        .map(|l| (l.id, if l.kind == ListKind::Audition { "默认".into() } else { l.name.clone() }))
        .collect()
}

impl App {
    pub(super) fn music_lists(&self) -> Vec<(ListId, String)> {
        visible_lists(&self.player.core.lock().lib, self.ui.list.list)
    }

    pub(super) fn select_music_list(&mut self, id: ListId) {
        {
            let mut g = self.player.core.lock();
            if g.lib.list(id).is_none() {
                return;
            }
            if g.settings.list.selected != Some(id) {
                g.settings.list.selected = Some(id);
                g.settings.list.selected_track = None;
                g.touch_settings();
            }
        }
        self.set_search_focus(false);
        let l = &mut self.ui.list;
        l.list = Some(id);
        l.restore_row = false;
        l.follow_playback = false;
        l.search.clear();
        l.selected.clear();
        l.ids.clear();
        l.ids_key = None;
        l.locate = None;
        l.scroll = 0;
        l.hover = None;
        l.anchor_track = None;
        l.reveal_tab = true;
        self.refresh_list();
    }

    pub(super) fn locate_current_track(&mut self) {
        let (track, list) = {
            let g = self.player.core.lock();
            let Some(track) = self.player.current(&g) else { return };
            // 同一首歌可能在多个列表里。优先回到播放来源，来源已删除或是快照时再找其它列表。
            let source = match &g.queue.source {
                Some(Source::List(id)) => Some(*id),
                _ => None,
            };
            let preferred = [source, self.ui.list.list].into_iter().flatten().filter_map(|id| g.lib.list(id));
            let Some(list) = preferred.chain(&g.lib.lists).find(|list| list.tracks.contains(&track)) else { return };
            (track, list.id)
        };

        if self.ui.list.list != Some(list) || !self.ui.list.search.is_empty() {
            self.select_music_list(list);
        } else {
            self.refresh_list();
        }
        let tabs = self.music_lists();
        let layout = Layout::of(self.sizes.list);
        let l = &mut self.ui.list;
        let Some(row) = l.ids.iter().position(|&id| id == track) else { return };
        l.selected = [track].into_iter().collect();
        l.follow_playback = true;
        l.anchor_track = Some(track);
        l.hover = None;
        l.reveal_tab = false;
        let tab_to = tabs.iter().position(|t| t.0 == list)
            .map_or(l.tab_scroll, |i| layout.reveal_tab(i, l.tab_scroll, tabs.len()));
        let to = layout.center_row(row, l.ids.len());
        let distance = (to - l.scroll).abs().max((tab_to - l.tab_scroll).abs());
        if distance == 0 {
            return;
        }
        let pages = distance as f32 / layout.rows.h as f32;
        // 远距离只滚动约两屏。速度最快时略过中间的整对行，保持交替底色、文字基线和速度连续。
        let delta = to - l.scroll;
        let skip = delta.signum() * (delta.abs() - 2 * layout.rows.h).max(0) / (2 * ROW_H) * (2 * ROW_H);
        l.locate = Some(LocateScroll {
            started: Instant::now(),
            duration: 0.20 + 0.12 * pages.sqrt().min(2.0),
            from: l.scroll, to, skip, thumb_scroll: l.scroll,
            tab_from: l.tab_scroll, tab_to,
        });
        self.start_locate_timer();
    }

    pub(super) fn tick_locate(&mut self, now: Instant) {
        let l = &mut self.ui.list;
        let Some(anim) = l.locate.as_mut() else { return };
        let t = (now.duration_since(anim.started).as_secs_f32() / anim.duration).min(1.0);
        // 轻起步，接近目标时逐渐减速，最后一帧精确停在目标像素上。
        let progress = 1.0 - (1.0 - t).powi(3) * (1.0 + 3.0 * t);
        let position = |from: i32, to: i32| {
            if t >= 1.0 { to } else { from + ((to - from) as f32 * progress).round() as i32 }
        };
        // 内容略过远处的行，滑块仍然连续走完全程。
        let thumb = position(anim.from, anim.to);
        let thumb_moved = thumb != anim.thumb_scroll;
        anim.thumb_scroll = thumb;
        let next = position(anim.from, anim.to - anim.skip) + if t >= 1.0 / 3.0 { anim.skip } else { 0 };
        let tab = position(anim.tab_from, anim.tab_to);
        if t >= 1.0 {
            l.locate = None;
        }
        if next != l.scroll || tab != l.tab_scroll || thumb_moved {
            if next != l.scroll {
                l.hover = None;
            }
            l.scroll = next;
            l.tab_scroll = tab;
            self.dirty(Pane::List);
        }
    }

    pub(super) fn music_list_at(&self, x: i32, y: i32) -> Option<ListId> {
        let lay = self.list_layout();
        if !lay.tabs.contains(x, y) {
            return None;
        }
        let tabs = self.music_lists();
        lay.tab_at(y, self.ui.list.tab_scroll, tabs.len()).map(|i| tabs[i].0)
    }

    pub(super) fn music_list_menu(&self) -> Vec<Item> {
        let mut items = vec![item("新建播放列表…", Act::NewList), item("文件夹新建为播放列表…", Act::FolderList)];
        let g = self.player.core.lock();
        if let Some(l) = self.ui.list.list.and_then(|id| g.lib.list(id)) {
            items.extend([Item::Sep, item("添加文件", Act::AddFiles), item("添加文件夹", Act::AddFolder)]);
            if matches!(l.kind, ListKind::User | ListKind::Local) {
                items.extend([Item::Sep, item("重命名播放列表…", Act::RenameList)]);
            }
            // 默认、喜爱等内置列表不能删
            if l.kind == ListKind::User {
                items.push(item("删除播放列表…", Act::DeleteList));
            }
        }
        items
    }

    pub(super) fn prompt_list_name(&mut self, rename: bool) {
        let (id, initial) = {
            let g = self.player.core.lock();
            if rename {
                let Some(l) = self.ui.list.list.and_then(|id| g.lib.list(id))
                    .filter(|l| matches!(l.kind, ListKind::User | ListKind::Local)) else { return };
                (Some(l.id), l.name.clone())
            } else {
                let mut name = "新建列表".to_string();
                let mut n = 2;
                while g.lib.lists.iter().any(|l| l.name == name) {
                    name = format!("新建列表 {n}");
                    n += 1;
                }
                (None, name)
            }
        };
        self.open_list_name(id, &initial, None);
    }

    /// 「删除播放列表…」：对当前选中的自建列表弹确认框
    pub(super) fn prompt_delete_list(&mut self) {
        let found = {
            let g = self.player.core.lock();
            self.ui.list.list.and_then(|id| g.lib.list(id)).filter(|l| l.kind == ListKind::User).map(|l| (l.id, l.name.clone(), l.tracks.len()))
        };
        if let Some((id, name, count)) = found {
            self.open_list_name(Some(id), &name, Some(count));
        }
    }

    /// 删除自建列表（歌曲文件不动）。正选中它时换到左栏里它上面的那个列表。
    pub(super) fn delete_music_list(&mut self, id: ListId) {
        let tabs = self.music_lists();
        if !self.player.core.lock().lib.delete_list(id) {
            return;
        }
        if self.ui.list.list == Some(id) {
            let at = tabs.iter().position(|t| t.0 == id).unwrap_or(0);
            let near = tabs.get(at.saturating_sub(1)).into_iter().chain(&tabs).find(|t| t.0 != id).map(|t| t.0);
            let next = near.unwrap_or_else(|| self.player.core.lock().lib.special_id(ListKind::Audition));
            self.select_music_list(next);
        }
        self.ui.list.ids_key = None;
        self.player.save(false);
        self.dirty_all();
    }

    pub(super) fn finish_list_name(&mut self, id: Option<ListId>, name: &str) {
        if name.trim().is_empty() {
            return;
        }
        let id = {
            let mut g = self.player.core.lock();
            match id {
                Some(id) if g.lib.rename_list(id, name) => id,
                Some(_) => return,
                None => g.lib.create_list(name),
            }
        };
        self.show_radio_tab(false);
        self.select_music_list(id);
        self.player.save(false);
    }
}
