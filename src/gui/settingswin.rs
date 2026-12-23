//! 「配置」窗口：切换分页、点药丸 / 勾选框即生效、下拉选择、文字输入、热键捕获、文件关联。

use windows::Win32::Foundation::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::anim::{Anim, Dir};
use super::app::App;
use super::menu::{Act, check};
use super::panels::frame;
use super::panels::pill;
use super::panels::settings::{self as sp, SettingsModel, State};
use super::popup::Popup;
use super::settings_layout::{self as lay, Btn, Choice, FORMATS, Item, Toggle, Widget};
use super::settings_model::{self as model, Field, Key, TAB_ASSOC};
use crate::config::{HotkeyAction, KeyCombo, Settings};
use crate::platform::shell::{self, Autostart};

pub struct SettingsWin {
    pub win: Popup,
    pub halo: Option<super::halo::HaloWin>,
    pub tab: usize,
    /// 正在输入的框
    pub focus: Option<Field>,
    /// 正在编辑的输入框（框, 已输入的文字）：数字输到一半（如 "-"）时照样显示，解析得了才写进设置
    pub edit: Option<(Field, String)>,
    pub hover: Option<usize>,
    pub hover_tab: Option<usize>,
    pub hover_cell: Option<usize>,
    /// 鼠标在窗口里（标题条上的光）
    pub inside: bool,
    /// 正在等按键的热键
    pub capturing: Option<HotkeyAction>,
    pub devices: Vec<crate::audio::devices::DeviceInfo>,
    assoc: Associations,
    pub status: String,
    pub drag: Option<(i32, i32)>,
    pub slider_drag: Option<lay::SliderKind>,
    /// 打开时框从中心长出来（原版）、关闭时缩回去；关闭动画播完由 tick_anim 销毁窗口
    pub anim: Option<Anim>,
    /// 开着「配置文件存放位置」时主体变暗（原版：约 0.47 秒里渐渐盖上 75% 的主体颜色）；Out = 正在变亮回来
    pub dim: Option<Anim>,
    pub update: super::about::UpdateState,
}

/// 变暗的程度（0 ~ 1）：照原版实测，先快后慢地变暗；关掉对话框时 0.2 秒变亮回来
fn dim_level(a: &Anim) -> f32 {
    let t = a.t().max(0.0);
    match a.dir {
        Dir::In => {
            let u = (t / 0.47).min(1.0);
            1.0 - (1.0 - u) * (1.0 - u)
        }
        Dir::Out => 1.0 - (t / 0.2).min(1.0),
    }
}

/// 下拉框里显示的当前选项
fn choice_label(sw: &SettingsWin, s: &Settings, c: Choice) -> String {
    match c {
        Choice::Device => {
            if s.audio.device_id.is_empty() {
                "系统默认设备".into()
            } else {
                sw.devices.iter().find(|d| d.id == s.audio.device_id).map_or("未知设备".into(), |d| d.name.clone())
            }
        }
        Choice::ProxyKind => model::proxy_label(s.network.kind).into(),
        Choice::LyricSource => s.lyrics.source.label().into(),
        Choice::TaskbarAlign => model::taskbar_align_label(s.taskbar_lyric.align).into(),
        Choice::DeskStyle => crate::gui::desklyric::style(s.desk_lyric.style).name.into(),
        Choice::DeskLines => format!("{} 行（拖动桌面歌词的上下边也能调整）", s.desk_lyric.line_count()),
    }
}

#[derive(Default)]
struct Associations {
    open_with: bool,
    registered: Vec<bool>,
    defaults: Vec<bool>,
}

impl Associations {
    fn refresh(&mut self) {
        self.registered = FORMATS.iter().map(|f| !f.2.is_empty() && shell::associated(f.2).iter().all(|&a| a)).collect();
        // 第一项是按钮上写的扩展名。比如 .oga 的默认程序不能决定 .ogg 的勾选。
        let exts: Vec<_> = FORMATS.iter().filter_map(|f| f.2.first().copied()).collect();
        let mut defaults = shell::default_formats(&exts).into_iter();
        self.defaults = FORMATS.iter().map(|f| !f.2.is_empty() && defaults.next().unwrap_or(false)).collect();
    }

    fn marks(&self) -> &[bool] {
        if self.open_with { &self.registered } else { &self.defaults }
    }

    fn summary(&self) -> String {
        let count = self.marks().iter().filter(|&&on| on).count();
        if self.open_with {
            return format!("已添加到「打开方式」：{count} 种格式\n勾选或取消可管理右键菜单中的 AirPlay3。\n双击文件使用的播放器由 Windows 单独设置。");
        }
        let missing = ["MP3", "FLAC", "OGG"].into_iter().filter(|&name| {
            FORMATS.iter().zip(&self.defaults).any(|(f, &on)| f.0 == name && !on)
        }).collect::<Vec<_>>();
        let hint = if missing.is_empty() { "MP3、FLAC、OGG 均已设为默认。".into() }
            else { format!("尚未设为默认：{}", missing.join("、")) };
        format!("已默认用 AirPlay3 打开：{count} 种格式\n{hint}\n勾选即可设为默认播放器，取消勾选清除默认关联。")
    }
}

/// 某个格式（或一组）的关联状态
fn assoc_on(assoc: &[bool], t: Toggle) -> bool {
    match t {
        Toggle::Format(i) => assoc.get(i).copied().unwrap_or(false),
        Toggle::Group(g) => {
            let mut shown = (0..FORMATS.len()).filter(|&i| !FORMATS[i].2.is_empty() && g.is_none_or(|t| t == FORMATS[i].1));
            shown.all(|i| assoc.get(i).copied().unwrap_or(false))
        }
        _ => false,
    }
}

impl App {
    pub fn open_settings(&mut self) {
        if let Some(s) = self.settings_win.as_mut() {
            // 正在关闭时又打开：重新长出来
            if s.anim.is_some_and(|a| a.dir == Dir::Out) {
                s.anim = Some(Anim::open(0.0));
                self.paint_settings();
            }
            if let Some(s) = &self.settings_win {
                s.win.show(true);
            }
            return;
        }
        let (x, y) = Popup::centered(sp::W, sp::H);
        let win = Popup::new(x, y, sp::W, sp::H, Some(self.bar_hwnd()), "配置");
        let devices = crate::audio::devices::list_devices();
        self.settings_win = Some(SettingsWin {
            win,
            halo: None,
            tab: 0,
            focus: None,
            edit: None,
            hover: None,
            hover_tab: None,
            hover_cell: None,
            inside: false,
            capturing: None,
            devices,
            assoc: Default::default(),
            status: String::new(),
            drag: None,
            slider_drag: None,
            anim: Some(Anim::open(0.0)),
            // 「配置文件存放位置」还开着：一打开就是暗的
            dim: self.cfgdir.is_some().then(|| Anim { t0: std::time::Instant::now() - std::time::Duration::from_secs(1), ..Anim::open(0.0) }),
            update: Default::default(),
        });
        self.settings_tab(model::TAB_GENERAL);
        if let Some(s) = &self.settings_win {
            s.win.show(true);
        }
    }

    /// 切到第 t 页
    pub fn settings_tab(&mut self, t: usize) {
        let Some(sw) = self.settings_win.as_mut() else { return };
        (sw.tab, sw.focus, sw.edit, sw.capturing, sw.hover, sw.hover_cell) = (t, None, None, None, None, None);
        sw.status.clear();
        if t == TAB_ASSOC {
            sw.assoc.open_with = false;
            self.refresh_assoc();
        } else if t == model::TAB_GENERAL {
            self.sync_autostart();
        }
        if let Some(sw) = self.settings_win.as_mut() {
            sw.win.dirty = true;
        }
        self.paint_settings();
    }

    fn sync_autostart(&self) {
        let mode = shell::autostart();
        let mut g = self.player.core.lock();
        let s = &mut g.settings.general;
        let (enabled, tray) = (mode != Autostart::Off, mode == Autostart::Tray);
        if (s.autostart, s.autostart_to_tray) != (enabled, tray) {
            s.autostart = enabled;
            s.autostart_to_tray = tray;
            g.touch_settings();
        }
    }

    fn refresh_assoc(&mut self) {
        let Some(sw) = self.settings_win.as_mut() else { return };
        sw.assoc.refresh();
    }

    /// 当前分页的控件和它们现在的状态
    fn settings_items(&self) -> Vec<(Item, State)> {
        let Some(sw) = self.settings_win.as_ref() else { return Vec::new() };
        if sw.tab == model::TAB_ABOUT { return super::about::items(&sw.update); }
        let g = self.player.core.lock();
        let s = &g.settings;
        let hk = &s.hotkeys;
        lay::layout(sw.tab, s.theme.colorful)
            .into_iter()
            .map(|it| {
                let mut st = State { enabled: true, ..Default::default() };
                match &it.w {
                    Widget::Pill { act, .. } => match *act {
                        Toggle::Key(k) => {
                            st.on = model::get(s, k);
                            st.enabled = model::enabled(s, k);
                            st.dim = !st.enabled;
                        }
                        Toggle::Hotkey(a) => {
                            st.on = !hk.disabled.contains(&a);
                            st.enabled = hk.enabled;
                            st.dim = !st.on || !hk.enabled;
                        }
                        Toggle::Format(i) => {
                            st.on = assoc_on(sw.assoc.marks(), *act);
                            st.enabled = !FORMATS[i].2.is_empty();
                            st.dim = !st.enabled;
                        }
                        Toggle::Group(_) => st.on = assoc_on(sw.assoc.marks(), *act),
                        Toggle::AssocMode { open_with } => st.on = sw.assoc.open_with == open_with,
                        Toggle::Act(Btn::Capture(a)) => {
                            st.enabled = hk.enabled && !hk.disabled.contains(&a);
                            st.dim = !st.enabled;
                            st.value = if sw.capturing == Some(a) {
                                "请按下自定义键盘热键".into()
                            } else {
                                let text = hk.combo(a).map_or("未设置".to_string(), |c| crate::platform::hotkeys::combo_text(&c));
                                // 注册失败（被其它程序占用）的热键直接标出来
                                if hk.enabled && hk.active(a) && self.hotkey_failed.contains(&a) { format!("{text}（已被占用）") } else { text }
                            };
                        }
                        Toggle::Act(Btn::DefaultApps) => {
                            st.value = if sw.assoc.registered.contains(&true) { "打开 Windows 默认应用设置" } else { "添加音频格式并打开 Windows 默认应用设置" }.into();
                        }
                        Toggle::Act(_) => {}
                    },
                    Widget::Text if sw.tab == TAB_ASSOC => st.value = sw.assoc.summary(),
                    Widget::Text if sw.tab == model::TAB_COLOR => {
                        st.value = format!("{} px", crate::gui::theme::halo_width());
                        st.enabled = s.theme.halo;
                        st.dim = !s.theme.halo;
                    }
                    Widget::Slider(lay::SliderKind::HaloWidth) => {
                        st.enabled = s.theme.halo;
                        st.dim = !s.theme.halo;
                    }
                    Widget::Check(k, _) => st.on = model::get(s, *k),
                    Widget::Drop(c) => {
                        st.value = choice_label(sw, s, *c);
                        st.enabled = *c != Choice::ProxyKind || s.network.proxy_enabled;
                    }
                    Widget::Edit(f, _) | Widget::Path(f, _) => {
                        st.enabled = !f.proxy() || s.network.proxy_enabled;
                        st.focused = sw.focus == Some(*f);
                        st.value = match &sw.edit {
                            Some((e, buf)) if e == f => if f.secret() { "*".repeat(buf.chars().count()) } else { buf.clone() },
                            _ => model::text(s, *f),
                        };
                    }
                    _ => {}
                }
                (it, st)
            })
            .collect()
    }

    pub fn paint_settings(&mut self) {
        let items = self.settings_items();
        let colorful = self.player.core.lock().settings.theme.colorful;
        let Some(sw) = self.settings_win.as_mut() else { return };
        let m = SettingsModel {
            tab: sw.tab,
            items: &items,
            hover: sw.hover,
            hover_tab: sw.hover_tab,
            hover_cell: sw.hover_cell,
            strip: if sw.inside { 1.0 } else { 0.0 },
            colorful,
        };
        let body = {
            sp::paint(&mut sw.win.canvas, &m);
            frame::body_rect(sw.win.canvas.w, sw.win.canvas.h)
        };
        // 开着「配置文件存放位置」：主体盖上主体颜色（与那个对话框选文件夹时变暗的颜色相同）
        let dimming = match sw.dim {
            Some(a) => {
                let k = dim_level(&a);
                if k > 0.0 {
                    let g = crate::gui::theme::g(32);
                    sw.win.canvas.fill(body, crate::gui::canvas::Rgba(g.0, g.1, g.2, (195.0 * k).round() as u8));
                    frame::seal_bottom_corners(&mut sw.win.canvas, false);
                }
                let done = a.t() >= if a.dir == Dir::In { 0.47 } else { 0.2 };
                if done && a.dir == Dir::Out {
                    sw.dim = None;
                }
                !done
            }
            None => false,
        };
        // 出错、提示的文字写在标题条上
        if !sw.status.is_empty() {
            sw.win.canvas.glow_text(&sw.status, pill::FONT, 10, 3, crate::gui::canvas::Rgba::gray(235), frame::TITLE_HALO, 2);
        }
        // 打开、关闭动画（还没播完就保持待重画）
        let animating = match sw.anim {
            Some(a) => {
                let going = super::anim::panel_frame(&mut sw.win.canvas, &a, if sw.inside { 1.0 } else { 0.0 });
                if !going && a.dir == Dir::In {
                    sw.anim = None;
                }
                going
            }
            None => false,
        };
        #[cfg(debug_assertions)]
        {
            sw.win.canvas.dump("settings");
            if sw.anim.is_some() || animating || dimming {
                sw.win.canvas.dump_seq("Settings", self.started.elapsed().as_millis());
            }
        }
        sw.win.present();
        sw.win.dirty = animating || dimming;
        self.sync_settings_ime(false);
    }

    /// 「配置文件存放位置」打开 / 关闭时，配置窗口变暗 / 变亮回来
    pub fn dim_settings(&mut self, on: bool) {
        if let Some(sw) = self.settings_win.as_mut() {
            let now_on = sw.dim.is_some_and(|a| a.dir == Dir::In);
            if on != now_on {
                sw.dim = Some(if on { Anim::open(0.0) } else { Anim::close(false) });
                sw.win.dirty = true;
            }
        }
    }

    fn set_status(&mut self, s: impl Into<String>) {
        if let Some(sw) = self.settings_win.as_mut() {
            sw.status = s.into();
        }
    }

    /// 开关：修改设置并让它立即生效
    fn toggle_key(&mut self, k: Key) {
        let p = self.player.clone();
        let v = {
            let mut g = p.core.lock();
            let v = !model::get(&g.settings, k);
            if !matches!(k, Key::Exclusive | Key::Autostart | Key::AutostartTray) {
                model::set(&mut g.settings, k, v);
                g.touch_settings();
            }
            v
        };
        match k {
            Key::Autostart | Key::AutostartTray => {
                let mode = match (k, v) {
                    (Key::Autostart, false) => Autostart::Off,
                    (Key::AutostartTray, true) => Autostart::Tray,
                    _ => Autostart::Window,
                };
                let ok = shell::set_autostart(mode);
                self.sync_autostart();
                if !ok || model::get(&p.core.lock().settings, k) != v {
                    self.set_status("设置开机启动失败");
                }
            }
            Key::Topmost => self.apply_topmost(),
            Key::Exclusive => {
                let mut a = p.core.lock().settings.audio.clone();
                a.exclusive = v;
                p.set_audio(&a);
            }
            Key::HotkeysEnabled => self.register_hotkeys(),
            Key::ShowLyric | Key::ShowCover | Key::EmbeddedPic | Key::LocalPic | Key::AutoDownload | Key::DownloadLyric | Key::UseCustomDir => {
                p.refresh_now_playing(&self.now, true);
                self.dirty_all();
            }
            Key::TaskbarLyric | Key::TaskbarTwoLines => self.sync_taskbar_lyric(),
            Key::Frost | Key::TransparentBody | Key::DarkBorder | Key::Halo => self.apply_theme(),
            Key::DeskLyric | Key::DeskLyricLocked => self.sync_desk_lyric(),
            _ => {}
        }
        p.save(false);
    }

    fn toggle_hotkey(&mut self, a: HotkeyAction) {
        {
            let mut g = self.player.core.lock();
            let d = &mut g.settings.hotkeys.disabled;
            if !d.remove(&a) {
                d.insert(a);
            }
            g.touch_settings();
        }
        self.register_hotkeys();
        self.player.save(false);
    }

    fn choose_defaults(&mut self, exts: &[&str]) {
        // 只查看系统设置时不重写安装版/便携版已有的打开命令。
        if !exts.is_empty() && shell::associated(exts).contains(&false) {
            let registered = shell::register_associations(exts);
            self.refresh_assoc();
            if !registered {
                return self.set_status("文件格式登记失败，请重试");
            }
        }
        if !shell::open_default_apps() {
            self.set_status("请手动打开 Windows 设置 → 应用 → 默认应用");
        }
    }

    fn associate(&mut self, exts: &[&str], on: bool) {
        if self.settings_win.as_ref().is_some_and(|sw| !sw.assoc.open_with) {
            if on {
                let (reg_ok, fta_ok) = shell::set_default_associations(exts);
                self.refresh_assoc();
                if !reg_ok {
                    return self.set_status("文件格式登记失败，请重试");
                }
                let applied = fta_ok && shell::default_formats(exts).iter().all(|&d| d);
                if applied {
                    self.set_status("");
                } else {
                    self.set_status("部分格式受系统限制，请在 Windows 默认应用中确认");
                    let _ = shell::open_default_apps();
                }
            } else {
                shell::clear_default_associations(exts);
                self.refresh_assoc();
                self.set_status("");
            }
            return;
        }
        if on {
            if !shell::register_associations(exts) {
                self.set_status("关联失败");
            }
        } else {
            shell::unassociate(exts);
            if !shell::associated(&lay::group_exts(None)).contains(&true) {
                shell::unregister_associations(&[]);
            }
        }
        self.refresh_assoc();
    }

    fn press_button(&mut self, b: Btn) {
        let p = self.player.clone();
        match b {
            Btn::ProjectHome => return crate::platform::shell::open(crate::updates::PROJECT_URL),
            Btn::ProjectIssues => return crate::platform::shell::open(crate::updates::ISSUES_URL),
            Btn::CheckUpdates => return self.check_updates(),
            Btn::ViewRelease => {
                if let Some(sw) = self.settings_win.as_ref() { crate::platform::shell::open(sw.update.release_url()); }
                return;
            }
            Btn::DataDir => self.open_cfgdir(),
            Btn::FileTypes => return self.settings_tab(TAB_ASSOC),
            Btn::DefaultApps => {
                let Some(sw) = &self.settings_win else { return };
                let exts = if sw.assoc.registered.contains(&true) { Vec::new() } else { lay::installer_exts(true, false) };
                return self.choose_defaults(&exts);
            }
            Btn::BrowseLyricDir => self.browse_lyric_dir(),
            Btn::ResetTaskbarPos => self.act(Act::TaskbarReset),
            Btn::ResetColors => self.set_theme(|t| {
                // 只恢复颜色与通透度：透明雾化、窗口黑边、边缘晕染及宽度、多彩设置项不动
                let (frost, dark_border, halo, halo_width, colorful) = (t.frost, t.dark_border, t.halo, t.halo_width, t.colorful);
                *t = crate::config::ThemeSettings { frost, dark_border, halo, halo_width, colorful, ..Default::default() };
            }),
            Btn::Capture(a) => {
                if let Some(sw) = self.settings_win.as_mut() {
                    sw.capturing = Some(a);
                }
                return;
            }
        }
        p.save(false);
    }

    /// 改「颜色透明」的设置，立即应用到所有窗口
    fn set_theme(&mut self, f: impl FnOnce(&mut crate::config::ThemeSettings)) {
        {
            let mut g = self.player.core.lock();
            f(&mut g.settings.theme);
            g.touch_settings();
        }
        self.apply_theme();
    }

    fn open_choice(&mut self, kind: Choice) {
        let items = match kind {
            Choice::Device => {
                let cur = self.player.core.lock().settings.audio.device_id.clone();
                let devs = self.settings_win.as_ref().map(|s| s.devices.clone()).unwrap_or_default();
                let mut v = vec![check("系统默认设备", None, cur.is_empty(), Act::SetDevice(String::new()))];
                v.extend(devs.iter().map(|d| check(&d.name, None, d.id == cur, Act::SetDevice(d.id.clone()))));
                v
            }
            Choice::ProxyKind => {
                let cur = self.player.core.lock().settings.network.kind;
                crate::config::ProxyKind::ALL.iter().map(|k| check(model::proxy_label(*k), None, *k == cur, Act::SetProxy(*k))).collect()
            }
            Choice::LyricSource => {
                use crate::lyrics::online::Provider;
                let cur = self.player.core.lock().settings.lyrics.source;
                Provider::ALL.iter().map(|p| check(p.label(), None, *p == cur, Act::SetLyricSource(*p))).collect()
            }
            Choice::TaskbarAlign => {
                let cur = self.player.core.lock().settings.taskbar_lyric.align;
                (0..3u8).map(|a| check(model::taskbar_align_label(a), None, a == cur, Act::TaskbarAlign(a))).collect()
            }
            // 与桌面歌词右键菜单的「配色」「显示行数」相同
            Choice::DeskStyle | Choice::DeskLines => {
                let want = if kind == Choice::DeskStyle { "配色" } else { "显示行数" };
                self.desk_menu()
                    .into_iter()
                    .find_map(|it| match it {
                        super::menu::Item::Sub { label, items } if label == want => Some(items),
                        _ => None,
                    })
                    .unwrap_or_default()
            }
        };
        self.popup(items);
    }

    fn browse_lyric_dir(&mut self) {
        let (tx, hwnd) = (self.async_tx.clone(), self.bar_hwnd().0 as isize);
        std::thread::spawn(move || {
            if let Some(d) = rfd::FileDialog::new().set_parent(&crate::platform::window::Parent(hwnd)).set_title("歌词文件存放位置").pick_folder() {
                let _ = tx.send(super::actions::AsyncMsg::LyricDir(d));
                unsafe {
                    let _ = PostMessageW(Some(HWND(hwnd as _)), super::app::WM_APP_ASYNC, WPARAM(0), LPARAM(0));
                }
            }
        });
    }

    /// 点了一个控件
    fn settings_click(&mut self, it: &Item, st: &State, x: i32, y: i32) {
        match &it.w {
            Widget::Pill { act, .. } => match *act {
                Toggle::Key(k) if st.enabled => self.toggle_key(k),
                Toggle::Hotkey(a) if st.enabled => self.toggle_hotkey(a),
                Toggle::Format(i) if st.enabled => self.associate(FORMATS[i].2, !st.on),
                Toggle::Group(g) => self.associate(&lay::group_exts(g), !st.on),
                Toggle::AssocMode { open_with } => {
                    if let Some(sw) = &mut self.settings_win {
                        sw.assoc.open_with = open_with;
                    }
                }
                Toggle::Act(b) if st.enabled => self.press_button(b),
                _ => {}
            },
            Widget::Check(k, _) => self.toggle_key(*k),
            Widget::Drop(c) if st.enabled => self.open_choice(*c),
            Widget::Edit(f, _) if st.enabled => {
                if let Some(sw) = self.settings_win.as_mut() {
                    sw.focus = Some(*f);
                }
            }
            Widget::Path(..) => self.browse_lyric_dir(),
            Widget::Swatches(k) => {
                let Some(n) = pill::swatch_at(it.r, k.presets().len(), x, y) else { return };
                if let Some(rgb) = k.presets().get(n).copied() {
                    self.set_theme(|t| match k {
                        model::Swatch::Body => {
                            t.body = rgb;
                            t.transparent_body = false;
                        }
                        model::Swatch::Focus => t.focus = rgb,
                    });
                    self.player.save(false);
                }
            }
            Widget::Slider(kind) if st.enabled => {
                let v = pill::slider_value(it.r, x);
                let k = *kind;
                self.set_theme(|t| match k {
                    lay::SliderKind::BorderAlpha => t.border_alpha = v,
                    lay::SliderKind::GlassClarity => t.glass_clarity = v,
                    lay::SliderKind::HaloWidth => t.halo_width = super::halo::slider_to_width(v),
                });
                if let Some(sw) = self.settings_win.as_mut() {
                    sw.slider_drag = Some(k);
                    unsafe { SetCapture(sw.win.hwnd) };
                }
            }
            _ => {}
        }
    }
}

fn modifiers() -> (bool, bool, bool, bool) {
    let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
    (down(VK_CONTROL), down(VK_MENU), down(VK_SHIFT), down(VK_LWIN) || down(VK_RWIN))
}

/// 能点的控件（文字、分隔线不算）
fn clickable(w: &Widget) -> bool {
    !matches!(w, Widget::Label(_) | Widget::Title(_) | Widget::Text | Widget::Groove(_))
}

impl App {
    pub fn settings_msg(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        if self.settings_win.as_ref()?.win.hwnd != hwnd {
            return None;
        }
        // 正在关闭（缩回去）：不再响应鼠标、键盘
        if self.settings_win.as_ref()?.anim.is_some_and(|a| a.dir == Dir::Out) {
            return ((WM_MOUSEFIRST..=WM_MOUSELAST).contains(&msg) || (WM_KEYFIRST..=WM_KEYLAST).contains(&msg)).then_some(LRESULT(0));
        }
        let (x, y) = (super::scale::lx(lp), super::scale::ly(lp));
        let items = self.settings_items();
        let hit = items.iter().position(|(it, _)| clickable(&it.w) && it.r.contains(x, y));
        match msg {
            WM_ACTIVATE if wp.0 as u16 != WA_INACTIVE as u16 && self.settings_win.as_ref()?.tab == TAB_ASSOC => {
                self.refresh_assoc();
                self.settings_win.as_mut()?.win.dirty = true;
                self.paint_settings();
                return None;
            }
            WM_MOUSEMOVE => {
                if let Some(kind) = self.settings_win.as_ref()?.slider_drag {
                    if let Some((it, _)) = items.iter().find(|(it, _)| it.w == Widget::Slider(kind)) {
                        let v = pill::slider_value(it.r, x);
                        self.set_theme(|t| match kind {
                            lay::SliderKind::BorderAlpha => t.border_alpha = v,
                            lay::SliderKind::GlassClarity => t.glass_clarity = v,
                            lay::SliderKind::HaloWidth => t.halo_width = super::halo::slider_to_width(v),
                        });
                    }
                    self.settings_win.as_mut()?.win.dirty = true;
                    self.paint_settings();
                    return Some(LRESULT(0));
                }
                let sw = self.settings_win.as_mut()?;
                if let Some((dx, dy)) = sw.drag {
                    let (cx, cy) = super::resize::cursor();
                    sw.win.move_to(cx - dx, cy - dy);
                    return Some(LRESULT(0));
                }
                if !sw.inside {
                    sw.inside = true;
                    sw.win.dirty = true;
                    let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                    unsafe {
                        let _ = TrackMouseEvent(&mut tme);
                    }
                }
                let ht = (0..model::TABS.len()).find(|i| sp::tab_rect(*i).contains(x, y));
                let cell = hit.and_then(|i| match &items[i].0.w {
                    Widget::Swatches(k) => pill::swatch_at(items[i].0.r, k.presets().len(), x, y),
                    _ => None,
                });
                if hit != sw.hover || ht != sw.hover_tab || cell != sw.hover_cell {
                    (sw.hover, sw.hover_tab, sw.hover_cell) = (hit, ht, cell);
                    sw.win.dirty = true;
                }
            }
            0x02A3 => {
                // WM_MOUSELEAVE
                let sw = self.settings_win.as_mut()?;
                (sw.inside, sw.hover, sw.hover_tab, sw.hover_cell) = (false, None, None, None);
                sw.win.dirty = true;
            }
            WM_LBUTTONDOWN => {
                if let Some(t) = (0..model::TABS.len()).find(|i| sp::tab_rect(*i).contains(x, y)) {
                    self.settings_tab(t);
                    return Some(LRESULT(0));
                } else if frame::close_rect(sp::W).contains(x, y) {
                    return self.close_settings();
                } else if let Some(i) = hit {
                    let (it, st) = items[i].clone();
                    if let Some(sw) = self.settings_win.as_mut() {
                        sw.capturing = None;
                        sw.status.clear();
                        // 点回正在编辑的输入框时保留已输入的文字
                        if !matches!(&it.w, Widget::Edit(f, _) if sw.focus == Some(*f)) {
                            (sw.focus, sw.edit) = (None, None);
                        }
                    }
                    self.settings_click(&it, &st, x, y);
                } else {
                    let sw = self.settings_win.as_mut()?;
                    (sw.focus, sw.edit, sw.capturing) = (None, None, None);
                    let (cx, cy) = super::resize::cursor();
                    sw.drag = Some((cx - sw.win.pos.0, cy - sw.win.pos.1));
                    unsafe { SetCapture(hwnd) };
                }
                self.settings_win.as_mut()?.win.dirty = true;
            }
            WM_LBUTTONUP => {
                let sw = self.settings_win.as_mut()?;
                sw.drag = None;
                if sw.slider_drag.take().is_some() {
                    self.player.save(false);
                }
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            super::ime::WM_IME_STARTCOMPOSITION => {
                self.sync_settings_ime(true);
                return None;
            }
            WM_CHAR => self.settings_char(wp.0 as u32),
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let a = self.settings_win.as_ref()?.capturing?;
                let vk = wp.0 as u32;
                if matches!(VIRTUAL_KEY(vk as u16), VK_CONTROL | VK_MENU | VK_SHIFT | VK_LWIN | VK_RWIN) {
                    return Some(LRESULT(0));
                }
                let combo = match VIRTUAL_KEY(vk as u16) {
                    VK_ESCAPE => None,
                    VK_BACK | VK_DELETE => Some(None),
                    _ => {
                        let (ctrl, alt, shift, win) = modifiers();
                        Some(Some(KeyCombo { ctrl, alt, shift, win, vk }))
                    }
                };
                if let Some(c) = combo {
                    self.bind_hotkey(a, c);
                }
                let sw = self.settings_win.as_mut()?;
                sw.capturing = None;
                sw.win.dirty = true;
            }
            WM_CLOSE => return self.close_settings(),
            _ => return None,
        }
        if self.settings_win.as_ref().is_some_and(|s| s.win.dirty) {
            self.paint_settings();
        }
        Some(LRESULT(0))
    }

    fn sync_settings_ime(&self, force: bool) {
        let Some(sw) = self.settings_win.as_ref() else { return };
        let Some(f) = sw.focus else { return };
        let items = self.settings_items();
        let Some((it, st)) = items.iter().find(|(it, _)| matches!(it.w, Widget::Edit(ef, _) if ef == f)) else { return };
        let tw = super::text::measure(&st.value, pill::FONT).0 as i32;
        let x = (it.r.x + 4).min(it.r.right() - 6 - tw) + tw + 1;
        let y = it.r.y + 4;
        super::ime::set_pos(sw.win.hwnd, x, y, (it.r.h - 8).max(12), force);
    }

    /// 在输入框里打字
    fn settings_char(&mut self, ch: u32) {
        let Some(f) = self.settings_win.as_ref().and_then(|s| s.focus) else { return };
        // 第一次按键时从设置里取出当前内容，之后都在编辑缓冲里改
        let mut cur = match &self.settings_win.as_ref().and_then(|s| s.edit.clone()) {
            Some((e, buf)) if *e == f => buf.clone(),
            _ => model::raw_text(&self.player.core.lock().settings, f),
        };
        match ch {
            8 => {
                cur.pop();
            }
            13 | 27 => {
                if let Some(sw) = self.settings_win.as_mut() {
                    (sw.focus, sw.edit) = (None, None);
                    sw.win.dirty = true;
                }
                self.player.save(false);
                return;
            }
            // 数字框只接受数字、负号、小数点
            c if f.numeric() && !char::from_u32(c).is_some_and(|ch| ch.is_ascii_digit() || ch == '-' || ch == '.') => return,
            c if c >= 32 => cur.extend(char::from_u32(c)),
            _ => {}
        }
        let applied = {
            let mut g = self.player.core.lock();
            let ok = model::set_text(&mut g.settings, f, &cur);
            if ok {
                g.touch_settings();
            }
            ok
        };
        if let Some(sw) = self.settings_win.as_mut() {
            sw.edit = Some((f, cur));
            sw.win.dirty = true;
        }
        if applied && f.taskbar() {
            self.sync_taskbar_lyric();
        }
        if applied && f == Field::DeskFont {
            self.sync_desk_lyric();
        }
    }

    fn bind_hotkey(&mut self, a: HotkeyAction, c: Option<KeyCombo>) {
        {
            let mut g = self.player.core.lock();
            g.settings.hotkeys.bindings.insert(a, c);
            g.touch_settings();
        }
        self.register_hotkeys();
        let failed = self.hotkey_failed.contains(&a);
        self.set_status(if failed { "这个热键已被其他程序占用，请换一个" } else { "" });
        self.player.save(false);
    }

    /// 关闭配置窗口：先缩回去（tick_anim 在动画播完后销毁窗口）
    pub fn close_settings(&mut self) -> Option<LRESULT> {
        if let Some(s) = self.settings_win.as_mut()
            && !s.anim.is_some_and(|a| a.dir == Dir::Out)
        {
            s.anim = Some(Anim::close(false));
            s.win.dirty = true;
            (s.drag, s.slider_drag, s.capturing) = (None, None, None);
            unsafe {
                if GetCapture() == s.win.hwnd {
                    let _ = ReleaseCapture();
                }
            }
        }
        self.player.save(false);
        Some(LRESULT(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::about::UpdateState;

    fn test_settings() -> SettingsWin {
        SettingsWin {
            win: Popup::offscreen(sp::W, sp::H), halo: None, tab: 0, focus: None, edit: None,
            hover: None, hover_tab: None, hover_cell: None, inside: true, capturing: None,
            devices: Vec::new(), assoc: Default::default(), status: String::new(), drag: None,
            slider_drag: None, anim: None, dim: None, update: Default::default(),
        }
    }

    #[test]
    fn association_checks_show_defaults_separately_from_open_with() {
        let (mut app, _) = super::super::lyrics_tests::headless();
        app.settings_win = Some(test_settings());
        app.settings_tab(TAB_ASSOC);
        let preview = std::env::var_os("AP3_ASSOC_PREVIEW").map(std::path::PathBuf::from);
        let render = |app: &App, name: &str| {
            if let Some(dir) = &preview {
                let items = app.settings_items();
                let mut canvas = crate::gui::canvas::Canvas::with_scale(sp::W, sp::H, 1.5);
                sp::paint(&mut canvas, &SettingsModel { tab: TAB_ASSOC, items: &items, hover: None,
                    hover_tab: None, hover_cell: None, strip: 1.0, colorful: true });
                canvas.save_png(&dir.join(name)).unwrap();
            }
        };
        render(&app, "defaults.png");
        let sw = app.settings_win.as_mut().unwrap();
        sw.assoc.registered = vec![true; FORMATS.len()];
        sw.assoc.defaults = FORMATS.iter().map(|f| f.0 == "FLAC").collect();
        let mark = |app: &App, name: &str| app.settings_items().into_iter().find_map(|(it, st)| {
            matches!(it.w, Widget::Pill { act: Toggle::Format(i), .. } if FORMATS[i].0 == name).then_some(st.on)
        }).unwrap();
        assert!(!mark(&app, "MP3") && mark(&app, "FLAC") && !mark(&app, "OGG"));
        assert!(app.settings_items().iter().any(|(_, st)| st.value.contains("MP3、OGG")));
        let (it, st) = app.settings_items().into_iter().find(|(it, _)| {
            matches!(it.w, Widget::Pill { act: Toggle::AssocMode { open_with: true }, .. })
        }).unwrap();
        app.settings_click(&it, &st, it.r.x, it.r.y);
        assert!(mark(&app, "MP3") && mark(&app, "FLAC") && mark(&app, "OGG"));
        if preview.is_some() {
            app.refresh_assoc();
            render(&app, "openwith.png");
        }
    }

    #[test]
    fn about_tab_click_and_async_result_reach_settings() {
        let (mut app, _) = super::super::lyrics_tests::headless();
        app.settings_win = Some(test_settings());
        let click = |app: &mut App, r: crate::gui::R| {
            let x = super::super::scale::to_px(r.x + r.w / 2);
            let y = super::super::scale::to_px(r.y + r.h / 2);
            assert!(app.settings_msg(HWND::default(), WM_LBUTTONDOWN, WPARAM(0), LPARAM(((y << 16) | x) as isize)).is_some());
        };
        click(&mut app, sp::tab_rect(model::TAB_ABOUT));
        let sw = app.settings_win.as_ref().unwrap();
        assert_eq!(sw.tab, model::TAB_ABOUT);
        assert!(matches!(sw.update, UpdateState::Idle), "切换页签不能自动检查更新");
        assert!(app.settings_items().iter().any(|(_, s)| s.value.contains(crate::updates::VERSION)));
        app.settings_win.as_mut().unwrap().update = UpdateState::Checking(42);
        let button = app.settings_items().into_iter().find(|(it, _)| matches!(it.w, Widget::Pill { act: Toggle::Act(Btn::CheckUpdates), .. })).unwrap();
        assert!(!button.1.enabled);
        click(&mut app, button.0.r); // disabled: 不得再次启动联网线程。
        assert!(matches!(app.settings_win.as_ref().unwrap().update, UpdateState::Checking(42)));
        app.async_tx.send(super::super::actions::AsyncMsg::UpdateChecked(41, Err("旧请求".into()))).unwrap();
        app.drain_async();
        assert!(matches!(app.settings_win.as_ref().unwrap().update, UpdateState::Checking(42)));
        let result = crate::updates::Release { tag: format!("v{}", crate::updates::VERSION), comparison: std::cmp::Ordering::Equal, url: crate::updates::RELEASES_URL.into() };
        app.async_tx.send(super::super::actions::AsyncMsg::UpdateChecked(42, Ok(result))).unwrap();
        app.drain_async();
        assert!(app.settings_items().iter().any(|(_, s)| s.value.contains("当前已是最新正式版")));
        assert!(app.settings_items().iter().any(|(it, s)| matches!(it.w, Widget::Pill { act: Toggle::Act(Btn::CheckUpdates), .. }) && s.enabled));
        app.settings_win = None;
        app.async_tx.send(super::super::actions::AsyncMsg::UpdateChecked(42, Err("窗口已关闭".into()))).unwrap();
        app.drain_async();
        assert!(app.settings_win.is_none(), "完成请求不能重新打开已关闭的配置窗口");
    }
}
