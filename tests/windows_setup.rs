//! 独立测试进程：将 HKCU 映射到临时子键，不能和其它注册表测试共用进程。
#![cfg(windows)]

use airplay3::{gui::installer_exts, platform::shell};
use airplay3::platform::shell::Autostart;
use windows::Win32::System::Registry::*;
use windows::core::{HSTRING, PCWSTR};

struct TestHive(HSTRING, HKEY);

fn fallback(ext: &str) -> Option<String> {
    let key = HSTRING::from(format!(r"Software\Classes\.{ext}"));
    let mut buf = [0u16; 128];
    let mut len = std::mem::size_of_val(&buf) as u32;
    unsafe {
        RegGetValueW(HKEY_CURRENT_USER, &key, PCWSTR::null(), RRF_RT_REG_SZ, None,
            Some(buf.as_mut_ptr().cast()), Some(&mut len)).ok().ok()?;
    }
    Some(String::from_utf16_lossy(&buf[..len as usize / 2 - 1]))
}

fn user_choice_val(ext: &str, name: &str) -> Option<String> {
    let key = HSTRING::from(format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.{ext}\UserChoice"));
    let name_h = HSTRING::from(name);
    let mut buf = [0u16; 128];
    let mut len = std::mem::size_of_val(&buf) as u32;
    unsafe {
        RegGetValueW(HKEY_CURRENT_USER, &key, &name_h, RRF_RT_REG_SZ, None,
            Some(buf.as_mut_ptr().cast()), Some(&mut len)).ok().ok()?;
    }
    Some(String::from_utf16_lossy(&buf[..len as usize / 2 - 1]))
}

fn set_other_user_choice(ext: &str) {
    let key = HSTRING::from(format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.{ext}\UserChoice"));
    let prog = HSTRING::from("Other.Player");
    let hash = HSTRING::from("DummyHash==");
    unsafe {
        RegSetKeyValueW(HKEY_CURRENT_USER, &key, &HSTRING::from("ProgId"), REG_SZ.0,
            Some(prog.as_ptr().cast()), (prog.len() as u32 + 1) * 2).ok().unwrap();
        RegSetKeyValueW(HKEY_CURRENT_USER, &key, &HSTRING::from("Hash"), REG_SZ.0,
            Some(hash.as_ptr().cast()), (hash.len() as u32 + 1) * 2).ok().unwrap();
    }
}

fn legacy_progid(ext: &str) -> Option<String> {
    let key = HSTRING::from(format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.{ext}"));
    let mut buf = [0u16; 128];
    let mut len = std::mem::size_of_val(&buf) as u32;
    unsafe {
        RegGetValueW(HKEY_CURRENT_USER, &key, &HSTRING::from("Progid"), RRF_RT_REG_SZ, None,
            Some(buf.as_mut_ptr().cast()), Some(&mut len)).ok().ok()?;
    }
    Some(String::from_utf16_lossy(&buf[..len as usize / 2 - 1]))
}

fn set_legacy_progid(ext: &str) {
    let key = HSTRING::from(format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.{ext}"));
    let val = HSTRING::from("cloudmusic.ogg");
    unsafe {
        RegSetKeyValueW(HKEY_CURRENT_USER, &key, &HSTRING::from("Progid"), REG_SZ.0,
            Some(val.as_ptr().cast()), (val.len() as u32 + 1) * 2).ok().unwrap();
    }
}

fn other_player(ext: &str) {
    let key = HSTRING::from(format!(r"Software\Classes\.{ext}"));
    let value = HSTRING::from("Other.Player");
    unsafe {
        RegSetKeyValueW(HKEY_CURRENT_USER, &key, PCWSTR::null(), REG_SZ.0,
            Some(value.as_ptr().cast()), (value.len() as u32 + 1) * 2).ok().unwrap();
    }
}

fn check_registration(registered: bool) {
    for ext in [".mp3", ".flac", ".ogg", ".m4a"] {
        let open_with = format!(r"Software\Classes\{ext}\OpenWithProgids");
        for (key, name) in [
            (open_with.as_str(), "AirPlay3.Audio"),
            (r"Software\Classes\Applications\AirPlay3.exe\SupportedTypes", ext),
            (r"Software\AirPlay3\Capabilities\FileAssociations", ext),
        ] {
            let found = unsafe {
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    &HSTRING::from(key),
                    &HSTRING::from(name),
                    RRF_RT_REG_SZ,
                    None,
                    None,
                    None,
                )
            };
            assert_eq!(found.is_ok(), registered, "{key}: {name}");
        }
    }
}

impl Drop for TestHive {
    fn drop(&mut self) {
        unsafe {
            let _ = RegOverridePredefKey(HKEY_CURRENT_USER, None);
            let _ = RegCloseKey(self.1);
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &self.0);
        }
    }
}

#[test]
fn setup_registers_only_requested_types_and_uninstalls_cleanly() {
    let name = HSTRING::from(format!(
        r"Software\AirPlay3SetupTest_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let mut key = HKEY::default();
    unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            &name,
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_ALL_ACCESS,
            None,
            &mut key,
            None,
        )
        .ok()
        .unwrap();
    }
    let _hive = TestHive(name, key);
    unsafe {
        RegOverridePredefKey(HKEY_CURRENT_USER, Some(key))
            .ok()
            .unwrap()
    };

    let audio = installer_exts(true, false);
    let lists = installer_exts(false, true);
    assert!(audio.contains(&"mp3") && audio.contains(&"flac") && audio.contains(&"wav"));
    assert!(audio.contains(&"ogg") && !audio.contains(&"oga"));
    assert!(audio.contains(&"m4a") && audio.contains(&"m4b"));
    assert!(!audio.contains(&"mp4") && !audio.contains(&"asf"));
    assert!(installer_exts(false, false).is_empty());
    assert!(lists.contains(&"cue") && lists.contains(&"m3u") && lists.contains(&"m3u8"));
    assert!(audio.iter().all(|ext| airplay3::media::is_audio_ext(ext)));
    assert!(shell::register_associations(&audio));
    check_registration(true);
    assert!(shell::associated(&audio).iter().all(|&v| v));
    assert_eq!(fallback("mp3"), None, "只登记打开方式时不写默认值");
    assert_eq!(user_choice_val("mp3", "ProgId"), None, "只登记打开方式时不写 UserChoice");
    other_player("aac");
    set_other_user_choice("mp3");
    set_legacy_progid("ogg");
    assert!(shell::install_associations(&audio));
    for ext in ["mp3", "flac", "ogg", "wav", "m4a", "m4b"] {
        assert_eq!(fallback(ext).as_deref(), Some("AirPlay3.Audio"), "{ext}");
        assert_eq!(user_choice_val(ext, "ProgId").as_deref(), Some("AirPlay3.Audio"), "UserChoice ProgId for {ext}");
        assert!(user_choice_val(ext, "Hash").is_some_and(|h| h.len() == 12), "UserChoice Hash for {ext}");
    }
    assert_eq!(legacy_progid("ogg"), None, "写入 UserChoice 时应清理遗留的同级 Progid");
    for ext in ["mp4", "asf", "oga", "mp2", "cue", "m3u"] {
        assert_eq!(fallback(ext), None, "{ext}");
        assert_eq!(user_choice_val(ext, "ProgId"), None, "{ext}");
    }
    assert_eq!(fallback("aac").as_deref(), Some("Other.Player"));
    assert_eq!(user_choice_val("aac", "ProgId").as_deref(), Some("AirPlay3.Audio"));
    shell::clear_default_associations(&["flac"]);
    assert_eq!(user_choice_val("flac", "ProgId"), None, "取消默认后应清除 UserChoice");
    assert!(shell::associated(&["flac"])[0], "取消默认时应保留打开方式登记");
    shell::unassociate(&["ogg"]);
    assert_eq!(fallback("ogg"), None);
    assert_eq!(user_choice_val("ogg", "ProgId"), None);
    assert!(shell::install_associations(&audio));
    assert_eq!(fallback("ogg").as_deref(), Some("AirPlay3.Audio"));
    assert_eq!(user_choice_val("ogg", "ProgId").as_deref(), Some("AirPlay3.Audio"));
    other_player("wav");
    set_other_user_choice("wav");
    assert!(shell::associated(&lists).iter().all(|&v| !v));
    assert_eq!(shell::autostart(), Autostart::Off);
    assert!(shell::register_associations(&lists));
    for mode in [Autostart::Window, Autostart::Tray, Autostart::Window] {
        assert!(shell::set_autostart(mode));
        assert_eq!(shell::autostart(), mode);
    }
    let all = installer_exts(true, true);
    shell::tidy_associations(&all);
    assert!(shell::associated(&all).iter().all(|&v| v));
    shell::unregister_self();
    check_registration(false);
    for ext in ["mp3", "flac", "ogg", "m4a", "m4b"] {
        assert_eq!(fallback(ext), None, "卸载后不应留下 {ext} 的默认值");
        assert_eq!(user_choice_val(ext, "ProgId"), None, "卸载后不应留下 {ext} 的 UserChoice");
    }
    for ext in ["aac", "wav"] {
        assert_eq!(fallback(ext).as_deref(), Some("Other.Player"));
    }
    assert_eq!(user_choice_val("wav", "ProgId").as_deref(), Some("Other.Player"), "卸载时不应删除指向其它程序的 UserChoice");
    assert_eq!(shell::autostart(), Autostart::Off);
    assert!(shell::associated(&all).iter().all(|&v| !v));
}
