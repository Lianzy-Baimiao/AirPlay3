# AirPlay3 Windows 媒体控制

作者：lianzy；版本：3.36.3；日期：2026-12-22。

## 使用

- 将鼠标停在任务栏的 AirPlay3 图标上，缩略图下方提供上一首、播放/暂停、下一首按钮。按钮使用按 DPI 绘制的大号图形，亮白主体配深色描边；播放/暂停图标和提示随状态变化，没有可播放内容时按钮禁用。
- Windows 系统媒体控制同步歌曲名、歌手、专辑、封面与播放状态，支持播放、暂停、前后切歌、停止，以及本地歌曲的进度跳转。播放器隐藏到托盘后也可控制。
- 开关位于「配置 → 全局热键 → 系统媒体控制 / 多媒体键盘」，默认开启。升级时保留原配置里明确关闭的选择，需要时手动开启；下方的播放/暂停、上一首、下一首子开关仍生效。
- 没有恢复播放队列时，可从当前浏览的歌单开始播放。已有队列时，切换浏览的歌单不会改变正在播放的队列。
- 主窗口隐藏到托盘时没有主窗口任务栏按钮，恢复主窗口后重新注册缩略图按钮。直播电台不接受进度跳转。

系统媒体服务暂时失败时会延时重试并保留开关选择。停止状态、切歌时的封面清除和恢复、暂停时同一秒内的精确跳转均会同步。

若缩略图按钮可见但点击无反应，先确认当前列表中有可播放的歌曲。复现时记下 Windows 版本和点击时间，在数据目录的 `airplay.log` 中搜索「任务栏媒体按钮」。注册成功后，每次收到有效点击都会记录操作名（Prev、PlayPause、Next），方便区分消息未收到和播放没有响应。

## 安装与升级

先退出已运行的 AirPlay3，再运行 `AirPlay3-v3.36.3-windows-x64-setup.exe` 安装或覆盖升级。便携版用户解压 `AirPlay3-v3.36.3-windows-x64.zip` 后运行 `AirPlay3.exe`；程序旁的 `AIRPLAY_CONFIG` 目录保存便携版配置与曲库。

发布页附带 `SHA256SUMS.txt` 供校验下载文件，源码可从同一发布页的 Source code 下载。程序包保留仓库的许可和第三方声明。

## 构建

GNU 构建沿用仓库 README。MSVC 构建需要 Rust MSVC 工具链、Visual Studio C++ 构建工具和 Windows SDK。将 `rc.exe` 加入 PATH，或指定 `AIRPLAY_RC`：

```powershell
# 按本机 Windows SDK 版本调整路径。
$env:AIRPLAY_RC = 'C:\Program Files (x86)\Windows Kits\10\bin\10.0.26100.0\x64\rc.exe'
$env:RUSTFLAGS = '-C target-feature=+crt-static'
cargo build --locked --release --target x86_64-pc-windows-msvc
```

上述 MSVC 构建静态链接 VC 运行库，输出位于 `target/x86_64-pc-windows-msvc/release/AirPlay3.exe`，文件版本为 `3.36.3.0`。使用 Inno Setup 6.7 / 7，并确保编译器的 `Languages/ChineseSimplified.isl` 存在；6.7 的简体中文翻译位于其官方源码对应版本的 `Files/Languages/Unofficial/ChineseSimplified.isl`。安装器从 EXE 读取版本：

```powershell
$releaseDir = (Resolve-Path 'target\x86_64-pc-windows-msvc\release').Path
ISCC.exe "/DBinDir=$releaseDir" installer/AirPlay3.iss
```

## 验证

```powershell
cargo test --locked
cargo test --locked --test windows_media -- --ignored --nocapture --test-threads=1
git diff --check
```

Windows 集成测试需要交互式桌面、Explorer 和音频输出设备，使用 debug 构建并串行运行。测试创建独立播放器、临时配置和静音音频，覆盖托盘操作、封面清除与恢复、精确跳转、退出清理，以及任务栏按钮在最小化、隐藏恢复后的操作。

图标测试覆盖透明度和 DPI 缩放；浅色/深色背景的实际绘制结果已检查。任务栏集成测试验证真实 Shell 注册与按钮消息处理，未通过重启 Explorer 验证恢复。
