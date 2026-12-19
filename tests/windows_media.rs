//! Windows 桌面集成回归：系统媒体会话与任务栏缩略图按钮。
//! 需要交互式 Windows 桌面、Explorer 和可用的音频输出设备；任务栏用例会显示自己的窗口。
//! 所有测试音频均为静音，串行运行：
//! `cargo test --test windows_media -- --ignored --nocapture --test-threads=1`

#![cfg(windows)]

use std::error::Error;
use std::fs::{self, File};
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use airplay3::config::{PlayMode, Settings};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as SessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
use windows::Win32::UI::Shell::THBN_CLICKED;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GetClassNameW, GetWindowLongPtrW, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible, PostMessageW, SC_MINIMIZE, SC_RESTORE, SW_HIDE, SW_SHOWNOACTIVATE, ShowWindow,
    WM_CLOSE, WM_COMMAND, WM_SYSCOMMAND, WS_EX_TOOLWINDOW,
};
use windows::core::BOOL;

type TestResult<T> = Result<T, Box<dyn Error>>;

const FIRST: &str = "系统媒体测试一";
const SECOND: &str = "系统媒体测试二";
const TICKS_PER_SECOND: f64 = 10_000_000.0;
const TIMEOUT: Duration = Duration::from_secs(20);
const POLL: Duration = Duration::from_millis(100);
const THUMB_PREVIOUS: usize = 0xA310;
const THUMB_PLAY_PAUSE: usize = 0xA311;
const THUMB_NEXT: usize = 0xA312;
const REGISTERED: &str = "任务栏媒体按钮已注册";

fn wait_for<T>(label: &str, mut check: impl FnMut() -> TestResult<Option<T>>) -> TestResult<T> {
    let started = Instant::now();
    let mut last_error = None;
    loop {
        match check() {
            Ok(Some(value)) => return Ok(value),
            Ok(None) => {}
            Err(error) => last_error = Some(error.to_string()),
        }
        if started.elapsed() >= TIMEOUT {
            return Err(format!("等待 {label} 超时；最后错误：{last_error:?}").into());
        }
        std::thread::sleep(POLL);
    }
}

// WinRT 操作也有超时，避免不可用的桌面服务让忽略测试永久挂起。
macro_rules! await_winrt {
    ($label:expr, $operation:expr) => {{
        let operation = $operation?;
        wait_for($label, || {
            // AsyncStatus::Started = 0；无需为这个常量增加 windows-future 直接依赖。
            if operation.Status()?.0 == 0 {
                Ok(None)
            } else {
                Ok(Some(operation.GetResults()?))
            }
        })?
    }};
}

struct Runtime;

impl Runtime {
    fn new() -> TestResult<Self> {
        unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
        Ok(Self)
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}

struct TestPlayer {
    root: PathBuf,
    exe_name: String,
    child: Option<Child>,
    passed: bool,
}

impl TestPlayer {
    fn start(in_tray: bool) -> TestResult<Self> {
        // Release 不识别 TEST_ALONE，不能让测试文件流入用户已经运行的实例。
        assert!(
            cfg!(debug_assertions),
            "请用 debug 构建运行此测试，不能加 --release"
        );
        let unique = format!(
            "{}_{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
        );
        let root = std::env::temp_dir().join(format!("airplay3_media_{unique}"));
        fs::create_dir(&root)?;
        let mut player = Self {
            root,
            exe_name: format!("AirPlay3_MediaTest_{unique}.exe"),
            child: None,
            passed: false,
        };
        let exe = player.root.join(&player.exe_name);
        fs::copy(env!("CARGO_BIN_EXE_AirPlay3"), &exe)?;
        let config = player.root.join("config");
        fs::create_dir(&config)?;
        let mut settings = Settings::default();
        settings.playback.volume = 0.0;
        settings.playback.muted = true;
        settings.playback.resume_last = false;
        settings.playback.mode = PlayMode::RepeatAll;
        settings.general.always_on_top = false;
        settings.general.close_to_tray = false;
        settings.hotkeys.enabled = false;
        settings.hotkeys.media_keys = true;
        settings.lyrics.local_pic = true;
        settings.lyrics.auto_download = false;
        settings.lyrics.download_lyric = false;
        settings.lyrics.album_pic = false;
        settings.lyrics.artist_pic = false;
        fs::write(
            config.join("config.json"),
            serde_json::to_vec_pretty(&settings)?,
        )?;
        let with_cover = player.root.join("with_cover");
        let without_cover = player.root.join("without_cover");
        fs::create_dir(&with_cover)?;
        fs::create_dir(&without_cover)?;
        image::RgbImage::from_pixel(32, 32, image::Rgb([48u8, 144, 96]))
            .save(with_cover.join("cover.png"))?;
        let first = with_cover.join(format!("{FIRST}.wav"));
        let second = without_cover.join(format!("{SECOND}.wav"));
        silent_wav(&first)?;
        silent_wav(&second)?;
        let mut command = Command::new(exe);
        if in_tray {
            command.arg("--tray");
        }
        command
            .args([first, second])
            .env("AIRPLAY3_TEST_ALONE", "1")
            .env("AIRPLAY3_CONFIG_DIR", &config)
            .current_dir(&player.root)
            // CREATE_NO_WINDOW：debug exe 不弹控制台，播放器窗口由 in_tray 决定。
            .creation_flags(0x0800_0000)
            .stdin(Stdio::null())
            .stdout(File::create(player.root.join("stdout.log"))?)
            .stderr(File::create(player.root.join("stderr.log"))?);
        for name in [
            "AIRPLAY3_TEST_OPEN",
            "AIRPLAY3_TEST_DRAG",
            "AIRPLAY3_DUMP",
            "AIRPLAY3_DUMP_SEQ",
        ] {
            command.env_remove(name);
        }
        player.child = Some(command.spawn()?);
        Ok(player)
    }

    fn pid(&self) -> u32 {
        self.child.as_ref().expect("测试子进程").id()
    }

    fn check_running(&mut self) -> TestResult<()> {
        if let Some(status) = self.child.as_mut().expect("测试子进程").try_wait()? {
            return Err(format!("测试播放器提前退出：{status}").into());
        }
        Ok(())
    }

    fn connect(&mut self, manager: &SessionManager) -> TestResult<(Session, HWND)> {
        let session = wait_for("独立播放器的媒体会话", || {
            self.check_running()?;
            find_session(manager, &self.exe_name)
        })?;
        let hwnd = wait_for("独立播放器的主窗口", || main_window(self.pid()))?;
        Ok((session, hwnd))
    }

    fn assert_owns(&self, hwnd: HWND) {
        // 句柄必须仍然属于自己的子进程，绝不向其它播放器发送消息。
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        assert_eq!(pid, self.pid());
    }

    fn post(&self, hwnd: HWND, message: u32, wp: usize, lp: isize) -> TestResult<()> {
        self.assert_owns(hwnd);
        unsafe { PostMessageW(Some(hwnd), message, WPARAM(wp), LPARAM(lp))? };
        Ok(())
    }

    fn thumb_click(&self, hwnd: HWND, button: usize) -> TestResult<()> {
        self.post(
            hwnd,
            WM_COMMAND,
            ((THBN_CLICKED as usize) << 16) | button,
            0,
        )
    }

    fn registration_count(&self) -> TestResult<usize> {
        let log = fs::read_to_string(self.root.join("config/airplay.log"))?;
        Ok(log.matches(REGISTERED).count())
    }

    fn wait_registration(&mut self, previous: usize) -> TestResult<usize> {
        wait_for("Shell 注册任务栏媒体按钮", || {
            self.check_running()?;
            let count = self.registration_count()?;
            Ok((count > previous).then_some(count))
        })
    }

    fn finish(&mut self, manager: &SessionManager, hwnd: HWND, session: Session) -> TestResult<()> {
        self.post(hwnd, WM_CLOSE, 0, 0)?;
        let status = wait_for("播放器正常退出", || {
            Ok(self.child.as_mut().unwrap().try_wait()?)
        })?;
        assert!(status.success(), "播放器退出失败：{status}");
        drop(session);
        wait_for("退出后系统媒体会话消失", || {
            Ok(find_session(manager, &self.exe_name)?
                .is_none()
                .then_some(()))
        })?;
        self.passed = true;
        Ok(())
    }
}

impl Drop for TestPlayer {
    fn drop(&mut self) {
        if let Some(child) = self.child.as_mut() {
            if !matches!(child.try_wait(), Ok(Some(_))) {
                let _ = child.kill();
            }
            let _ = child.wait();
        }
        if self.passed {
            // root 由本测试使用唯一名称创建，仅删除自己持有的临时目录。
            let _ = fs::remove_dir_all(&self.root);
        } else {
            eprintln!(
                "Windows 媒体测试失败，保留诊断目录：{}",
                self.root.display()
            );
            for name in ["config/airplay.log", "stderr.log", "stdout.log"] {
                if let Ok(log) = fs::read_to_string(self.root.join(name)) {
                    eprintln!("{name}:\n{log}");
                }
            }
        }
    }
}

fn silent_wav(path: &Path) -> TestResult<()> {
    let rate = 48_000u32;
    let bytes = rate * 120 * 2; // 120 秒、单声道、16-bit PCM。
    let mut header = Vec::with_capacity(44);
    header.extend_from_slice(b"RIFF");
    header.extend_from_slice(&(36 + bytes).to_le_bytes());
    header.extend_from_slice(b"WAVEfmt ");
    header.extend_from_slice(&16u32.to_le_bytes());
    header.extend_from_slice(&1u16.to_le_bytes());
    header.extend_from_slice(&1u16.to_le_bytes());
    header.extend_from_slice(&rate.to_le_bytes());
    header.extend_from_slice(&(rate * 2).to_le_bytes());
    header.extend_from_slice(&2u16.to_le_bytes());
    header.extend_from_slice(&16u16.to_le_bytes());
    header.extend_from_slice(b"data");
    header.extend_from_slice(&bytes.to_le_bytes());
    let mut file = File::create(path)?;
    file.write_all(&header)?;
    file.set_len(44 + bytes as u64)?;
    Ok(())
}

fn find_session(manager: &SessionManager, exe_name: &str) -> TestResult<Option<Session>> {
    let sessions = manager.GetSessions()?;
    for index in 0..sessions.Size()? {
        let session = sessions.GetAt(index)?;
        let id = session.SourceAppUserModelId()?.to_string().to_lowercase();
        if id.contains(&exe_name.to_lowercase()) {
            return Ok(Some(session));
        }
    }
    Ok(None)
}

fn main_window(pid: u32) -> TestResult<Option<HWND>> {
    struct Search {
        pid: u32,
        found: Option<HWND>,
    }
    unsafe extern "system" fn visit(hwnd: HWND, param: LPARAM) -> BOOL {
        let search = unsafe { &mut *(param.0 as *mut Search) };
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid == search.pid
            && unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32 & WS_EX_TOOLWINDOW.0 == 0
        {
            let mut name = [0u16; 64];
            let count = unsafe { GetClassNameW(hwnd, &mut name) };
            if String::from_utf16_lossy(&name[..count.max(0) as usize]) == "AIRPLAY_GUI_CLASS" {
                search.found = Some(hwnd);
            }
        }
        BOOL(1)
    }
    let mut search = Search { pid, found: None };
    unsafe { EnumWindows(Some(visit), LPARAM(&mut search as *mut Search as isize))? };
    Ok(search.found)
}

#[derive(Debug)]
struct Snapshot {
    title: String,
    has_thumbnail: bool,
    status: Status,
    position: f64,
    duration: f64,
    buttons: [bool; 6],
}

impl Snapshot {
    fn read(session: &Session) -> TestResult<Self> {
        let media = await_winrt!("歌曲信息", session.TryGetMediaPropertiesAsync());
        let info = session.GetPlaybackInfo()?;
        let controls = info.Controls()?;
        let timeline = session.GetTimelineProperties()?;
        // windows-core 0.62 的 Type::from_abi(null) 返回 Error::empty()，其 HRESULT
        // 为 S_OK；只有这种成功调用后的空引用表示没有封面，真实失败必须继续报错。
        let has_thumbnail = match media.Thumbnail() {
            Ok(_) => true,
            Err(error) if error.code().is_ok() => false,
            Err(error) => return Err(error.into()),
        };
        Ok(Self {
            title: media.Title()?.to_string(),
            has_thumbnail,
            status: info.PlaybackStatus()?,
            position: timeline.Position()?.Duration as f64 / TICKS_PER_SECOND,
            duration: (timeline.EndTime()?.Duration - timeline.StartTime()?.Duration) as f64
                / TICKS_PER_SECOND,
            buttons: [
                controls.IsPlayEnabled()?,
                controls.IsPauseEnabled()?,
                controls.IsStopEnabled()?,
                controls.IsNextEnabled()?,
                controls.IsPreviousEnabled()?,
                controls.IsPlaybackPositionEnabled()?,
            ],
        })
    }
}

fn wait_snapshot(
    label: &str,
    session: &Session,
    matches: impl Fn(&Snapshot) -> bool,
) -> TestResult<Snapshot> {
    let mut last = String::new();
    let result = wait_for(label, || {
        let snapshot = Snapshot::read(session)?;
        last = format!("{snapshot:?}");
        Ok(matches(&snapshot).then_some(snapshot))
    });
    match result {
        Ok(snapshot) => {
            eprintln!("{label}: {snapshot:?}");
            Ok(snapshot)
        }
        Err(error) => Err(format!("{error}；最后会话状态：{last}").into()),
    }
}

#[test]
#[ignore = "需要交互式 Windows 桌面、Explorer、可用音频输出设备以及 debug 构建"]
fn system_media_controls_work_while_in_tray() -> TestResult<()> {
    let _runtime = Runtime::new()?;
    let manager = await_winrt!("系统媒体会话管理器", SessionManager::RequestAsync());
    let mut player = TestPlayer::start(true)?;
    let (session, hwnd) = player.connect(&manager)?;
    assert!(
        !unsafe { IsWindowVisible(hwnd) }.as_bool(),
        "--tray 应保持主窗口隐藏"
    );
    let initial = wait_snapshot("托盘中播放第一首", &session, |s| {
        s.status == Status::Playing
            && s.title == FIRST
            && s.has_thumbnail
            && (s.duration - 120.0).abs() < 0.1
            // Windows 会按播放状态过滤 Play/Pause，播放中只要求 Pause 可用。
            && s.buttons[1..].iter().all(|enabled| *enabled)
    })?;
    assert!((0.0..120.0).contains(&initial.position));

    assert!(await_winrt!("Pause 命令", session.TryPauseAsync()));
    wait_snapshot("暂停", &session, |s| {
        s.status == Status::Paused && s.title == FIRST && s.buttons[0]
    })?;
    for ticks in [301_000_000i64, 308_000_000] {
        let target = ticks as f64 / TICKS_PER_SECOND;
        let label = format!("暂停时精确跳转到 {target:.1} 秒");
        assert!(await_winrt!(
            &label,
            session.TryChangePlaybackPositionAsync(ticks)
        ));
        wait_snapshot(&label, &session, |s| {
            s.status == Status::Paused && s.title == FIRST && (s.position - target).abs() < 0.02
        })?;
    }
    assert!(await_winrt!("Play 命令", session.TryPlayAsync()));
    let resumed = wait_snapshot("继续播放", &session, |s| {
        s.status == Status::Playing && s.title == FIRST
    })?;
    // 播放中 Windows 可以拒绝 Play；无论是否接受，都不能因此切成暂停。
    let accepted = await_winrt!("重复 Play 命令", session.TryPlayAsync());
    eprintln!("重复 Play 被系统接受：{accepted}");
    // 必须继续推进时间，避免命令尚未消费时读到旧的 Playing 误判通过。
    wait_snapshot("重复 Play 仍然播放", &session, |s| {
        s.status == Status::Playing && s.position > resumed.position + 1.0
    })?;

    assert!(await_winrt!("Next 命令", session.TrySkipNextAsync()));
    wait_snapshot("下一首", &session, |s| {
        s.status == Status::Playing
            && s.title == SECOND
            && !s.has_thumbnail
            && (s.duration - 120.0).abs() < 0.1
    })?;
    assert!(await_winrt!(
        "Previous 命令",
        session.TrySkipPreviousAsync()
    ));
    wait_snapshot("上一首", &session, |s| {
        s.status == Status::Playing && s.title == FIRST && s.has_thumbnail
    })?;
    assert!(await_winrt!(
        "Seek 命令",
        session.TryChangePlaybackPositionAsync(30 * 10_000_000)
    ));
    wait_snapshot("跳转到 30 秒", &session, |s| {
        s.status == Status::Playing && (29.9..35.0).contains(&s.position)
    })?;
    assert!(await_winrt!("Stop 命令", session.TryStopAsync()));
    wait_snapshot("停止", &session, |s| {
        s.status == Status::Stopped && s.title == FIRST
    })?;
    assert!(await_winrt!("停止后 Play 命令", session.TryPlayAsync()));
    wait_snapshot("停止后重新播放", &session, |s| {
        s.status == Status::Playing && s.title == FIRST && s.position < 5.0
    })?;
    assert!(
        !unsafe { IsWindowVisible(hwnd) }.as_bool(),
        "系统媒体操作不应弹出主窗口"
    );

    player.finish(&manager, hwnd, session)
}

fn assert_paused_for(session: &Session, title: &str, interval: Duration) -> TestResult<()> {
    let started = Instant::now();
    loop {
        let snapshot = Snapshot::read(session)?;
        assert_eq!(
            snapshot.status,
            Status::Paused,
            "无效消息不应改变暂停状态：{snapshot:?}"
        );
        assert_eq!(snapshot.title, title, "无效消息不应切换曲目");
        let Some(remaining) = interval.checked_sub(started.elapsed()) else {
            return Ok(());
        };
        std::thread::sleep(POLL.min(remaining));
    }
}

#[test]
#[ignore = "需要交互式 Windows 桌面、Explorer、音频设备和 debug 构建；会显示独立测试窗口，请串行运行"]
fn taskbar_controls_survive_minimize_and_hide_restore() -> TestResult<()> {
    let _runtime = Runtime::new()?;
    let manager = await_winrt!("系统媒体会话管理器", SessionManager::RequestAsync());
    let mut player = TestPlayer::start(false)?;
    let (session, hwnd) = player.connect(&manager)?;
    wait_for("主窗口显示", || {
        Ok(unsafe { IsWindowVisible(hwnd) }.as_bool().then_some(()))
    })?;
    player.wait_registration(0)?;
    wait_snapshot("任务栏测试开始播放", &session, |s| {
        s.status == Status::Playing && s.title == FIRST
    })?;

    player.thumb_click(hwnd, THUMB_PLAY_PAUSE)?;
    wait_snapshot("任务栏暂停", &session, |s| {
        s.status == Status::Paused && s.title == FIRST
    })?;
    // 分别检查，防止两个错误消息都误执行后相互抵消，产生假通过。
    player.post(hwnd, WM_COMMAND, THUMB_PLAY_PAUSE, 0)?;
    assert_paused_for(&session, FIRST, Duration::from_millis(250))?;
    player.post(
        hwnd,
        WM_COMMAND,
        ((THBN_CLICKED as usize) << 16) | THUMB_PLAY_PAUSE,
        1,
    )?;
    assert_paused_for(&session, FIRST, Duration::from_millis(250))?;
    // 缩略图通知有时附带窗口句柄，仍须依照 HIWORD / LOWORD 分派。
    player.post(hwnd, WM_COMMAND, ((THBN_CLICKED as usize) << 16) | THUMB_PLAY_PAUSE, hwnd.0 as isize)?;
    wait_snapshot("任务栏带 HWND 的通知继续播放", &session, |s| {
        s.status == Status::Playing && s.title == FIRST
    })?;
    player.thumb_click(hwnd, THUMB_NEXT)?;
    wait_snapshot("任务栏下一首", &session, |s| {
        s.status == Status::Playing && s.title == SECOND
    })?;
    player.thumb_click(hwnd, THUMB_PREVIOUS)?;
    wait_snapshot("任务栏上一首", &session, |s| {
        s.status == Status::Playing && s.title == FIRST
    })?;

    player.post(hwnd, WM_SYSCOMMAND, SC_MINIMIZE as usize, 0)?;
    wait_for("窗口最小化", || {
        Ok(unsafe { IsIconic(hwnd) }.as_bool().then_some(()))
    })?;
    player.thumb_click(hwnd, THUMB_PLAY_PAUSE)?;
    wait_snapshot("最小化后暂停", &session, |s| {
        s.status == Status::Paused && s.title == FIRST
    })?;
    assert!(
        unsafe { IsIconic(hwnd) }.as_bool(),
        "任务栏暂停不应还原窗口"
    );
    player.thumb_click(hwnd, THUMB_PLAY_PAUSE)?;
    wait_snapshot("最小化后继续播放", &session, |s| {
        s.status == Status::Playing && s.title == FIRST
    })?;
    assert!(
        unsafe { IsIconic(hwnd) }.as_bool(),
        "任务栏播放不应还原窗口"
    );
    player.post(hwnd, WM_SYSCOMMAND, SC_RESTORE as usize, 0)?;
    wait_for("窗口从最小化还原", || {
        Ok(
            (unsafe { IsWindowVisible(hwnd) }.as_bool() && !unsafe { IsIconic(hwnd) }.as_bool())
                .then_some(()),
        )
    })?;

    player.thumb_click(hwnd, THUMB_PLAY_PAUSE)?;
    wait_snapshot("隐藏前暂停", &session, |s| {
        s.status == Status::Paused && s.title == FIRST
    })?;
    let registrations = player.registration_count()?;
    player.assert_owns(hwnd);
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
    wait_for("窗口隐藏", || {
        Ok((!unsafe { IsWindowVisible(hwnd) }.as_bool()).then_some(()))
    })?;
    // 保持隐藏一段可观测时间，让 Shell 处理任务栏移除，同时确认播放状态不变。
    assert_paused_for(&session, FIRST, Duration::from_millis(250))?;
    player.assert_owns(hwnd);
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    wait_for("隐藏窗口重新显示", || {
        Ok(unsafe { IsWindowVisible(hwnd) }.as_bool().then_some(()))
    })?;
    player.wait_registration(registrations)?;
    player.thumb_click(hwnd, THUMB_NEXT)?;
    wait_snapshot("恢复后任务栏下一首", &session, |s| {
        s.status == Status::Playing && s.title == SECOND
    })?;

    player.finish(&manager, hwnd, session)
}
