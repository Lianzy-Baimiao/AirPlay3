#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! AirPlay3 —— 程序入口。

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicIsize, Ordering};

use airplay3::config::DataDirs;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let files: Vec<PathBuf> = args.iter().filter(|a| !a.starts_with("--")).map(PathBuf::from).collect();
    let start_in_tray = args.iter().any(|a| a == "--tray");

    // 安装向导的可选任务：不启动播放器、不创建配置目录。
    if args.first().is_some_and(|s| s == "--setup") {
        use airplay3::platform::shell;
        let has = |flag: &str| args.iter().any(|s| s == flag);
        let exts = airplay3::gui::installer_exts(has("--audio"), has("--playlists"));
        let _apartment = airplay3::platform::com::UiApartment::new().ok();
        if has("--check-defaults") {
            // 安装完成页只在仍需用户确认时显示设置入口。只查询本次所选格式。
            if !exts.iter().all(|ext| shell::is_default_player(ext)) {
                std::process::exit(2);
            }
            return;
        }
        let mut ok = exts.is_empty() || if has("--set-defaults") {
            shell::install_associations(&exts)
        } else {
            shell::register_associations(&exts)
        };
        if has("--autostart") {
            ok &= shell::set_autostart(if has("--tray") { shell::Autostart::Tray } else { shell::Autostart::Window });
        }
        if has("--default-apps") {
            ok &= shell::open_default_apps();
        }
        if !ok {
            std::process::exit(1);
        }
        return;
    }

    // 卸载程序调用：删掉指向本 exe 的文件关联和开机启动后退出（不开窗口、不建数据目录）
    if args.iter().any(|a| a == "--unregister") {
        airplay3::platform::shell::unregister_self();
        return;
    }

    // 单实例：已有实例时把文件交给它（或只激活它的窗口）后退出。
    // 仅调试构建：AIRPLAY3_TEST_ALONE 时不管别的实例（自测用的副本不会把测试文件交给用户正在用的程序）
    #[cfg(debug_assertions)]
    let alone = std::env::var_os("AIRPLAY3_TEST_ALONE").is_some();
    #[cfg(not(debug_assertions))]
    let alone = false;
    if !alone && !airplay3::platform::instance::acquire() && airplay3::platform::instance::forward(&files) {
        return;
    }

    let dirs = DataDirs::resolve();
    airplay3::util::logger::init(&dirs.log_file());
    airplay3::media::zip::cleanup_stale_cache();
    log::info!("AirPlay3 {} 启动，配置目录 {}", env!("CARGO_PKG_VERSION"), dirs.root.display());

    // 后台线程（播放、导入、歌词下载）状态变化时，向播放条窗口投递重绘消息
    static BAR: AtomicIsize = AtomicIsize::new(0);
    let repaint: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {
        let h = BAR.load(Ordering::Acquire);
        if h != 0 {
            airplay3::gui::app::post_repaint(h);
        }
    });
    let ctl = airplay3::controller::start(dirs, repaint);
    if files.is_empty() {
        ctl.player.restore_session();
    } else {
        airplay3::controller::open_files(&ctl.player, files);
    }
    airplay3::gui::run(ctl.player.clone(), ctl.now.clone(), ctl.cmds.clone(), start_in_tray, &BAR);
    ctl.player.save(true);
    airplay3::media::zip::cleanup_session_cache();
    log::info!("退出");
}
