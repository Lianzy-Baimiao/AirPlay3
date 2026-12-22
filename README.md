<p align="center"><img src="assets/icon_256.png" width="96" alt="AirPlay3"></p>

<h1 align="center">AirPlay3 · Rust 重写版</h1>

<p align="center">用 Rust 重写复活的经典极简本地音乐播放器 · 乐声飞扬 聆听彼此</p>

> **「经典软件回归计划」第一步**：将陪伴过我们但早已停更的 Windows 经典小软件用现代技术重新实现，让它们在 Windows 10 / 11 上继续轻快好用。

## 项目简介

AirPlay3（2012）是一款经典的国产轻量音乐播放器，由播放条、歌词图片、均衡器、音乐列表四块磁吸半透明小窗口组成。原程序早已停更且在线服务全部关闭。本项目在无源码情况下逆向还原原版布局、动画与磁吸手感，所有图标与标志均为代码自绘，不含原版图片资源。谨以此向原作者致敬。

## 界面预览

| 播放中（封面与歌曲信息） | 同步滚动歌词 |
| :---: | :---: |
| ![播放中](docs/images/screenshot-main.png) | ![歌词](docs/images/screenshot-lyrics.png) |

![颜色透明](docs/images/screenshot-colors.png)

## 核心特性

### 界面与视觉
- **原版磁吸多窗**：播放条、歌词图片、均衡器、音乐列表四窗联动；靠近屏幕边缘或其它面板 12px 自动吸附，拖播放条整组移动，拖子面板单独脱离，支持自由拉伸尺寸。
- **全玻璃与主题定制**：支持 48 种整体色、16 种焦点色、「透明面板」全窗毛玻璃模式、「边框透明」与「玻璃通透」无级调节，以及独立的「圆角黑边」与「柔和边缘晕染（1~10px）」。
- **高 DPI 无损矢量缩放**：支持 100% ~ 300% 界面缩放（跟随显示器 DPI、菜单滑块或 `Ctrl + 滚轮`），文字与矢量控件按物理像素重绘，300% 放大依然锐利清晰。
- **灵动交互**：复刻原版中心展开/收起窗口动画；支持鼠标离开自动渐隐附属面板；双击播放条空白处快速切换双条「迷你模式」。

### 歌词与封面
- **多形态歌词**：主界面歌词面板、桌面歌词（1~12 行自适应、8 套配色、锁定穿透）与任务栏嵌入歌词；主界面与桌面歌词均支持**逐字/逐词卡拉 OK 填色**（增强 LRC / YRC）及上下拖动选句跳转，超长单句自动随进度平滑横滚。
- **悬停快捷调节**：鼠标移入歌词面板顶部浮出工具栏，支持调节面板背景明暗、歌词 ±0.5s 微调与复位、一键打开歌词搜索下载窗口。
- **精准自动匹配**：内置免费免密钥的 [LrcAPI](https://docs.lrc.cx) + [LRCLIB](https://lrclib.net) 双源（支持自建 LrcAPI），具备繁简合一、多合作歌手识别、时长跨度与版本校验（自动过滤广场舞 / DJ / 纯音乐占位误配）；支持 iTunes / Deezer / 维基百科封面与艺人图下载并缓存到本地。
- **本地兼容**：自动识别 GBK / UTF-8 / Big5 编码与乱码修复，支持同名、目录模糊匹配及音频内嵌歌词/封面。

### 音频引擎与歌单
- **全格式原生解码**：支持 MP3、FLAC、OGG、WAV、AIFF、M4A（AAC / ALAC）、WMA、AC3，以及自带纯 Rust 逐样本精确解码器的 **APE、TTA、WavPack、Musepack、TAK、DTS（含 DTS-HD MA 无损）**。
- **专业回放**：支持无缝衔接（Gapless）、CUE 分轨、WASAPI 共享 / 独占输出、前置放大 + 10 段均衡器（含多套预设）及断点续播。
- **高效歌单管理**：支持多自建列表、文件夹直接导入为列表、拼音首字母搜索（如 `zjl` 搜周杰伦）、多种排序、一键平滑定位当前曲目、自定义列显示（序号 / 艺人 / 专辑 / 时长 / 斑马线）及左侧分栏自动隐藏；导入外部 M3U / M3U8 / PLS / WPL / XSPF / TTPL / APL 列表。

### 系统集成
- **Windows 媒体与任务栏**：完整接入系统媒体控制（SMTC 锁屏/媒体面板同步与进度跳转）、任务栏缩略图播放控制按钮、多媒体键、全局热键与全局鼠标滚轮。
- **一键文件关联**：「配置 → 文件关联」支持按格式一键设为 Windows 默认播放器或管理右键「打开方式」。

## 下载与安装

前往 [Releases](../../releases) 下载最新版本：

- **安装版（`AirPlay3-vX.Y.Z-windows-x64-setup.exe`）**：装入当前用户目录，无需管理员权限，支持覆盖升级；数据默认保存在 `%APPDATA%\AirPlay3`。
- **便携版（`AirPlay3-vX.Y.Z-windows-x64.zip`）**：解压即用，配置与曲库保存在程序旁的 `AIRPLAY_CONFIG` 目录，可随文件夹整体迁移（也可在「配置 → 基本设置」中随时切换数据存放位置）。

**常用操作**：直接拖入文件/文件夹即可添加播放；右键播放条或托盘图标打开主菜单；命令行支持 `AirPlay3.exe <文件或目录>` 及 `--tray` 静默缩至托盘启动。

## 从源码构建

**GNU 工具链**（需 `x86_64-pc-windows-gnu` 与完整 MinGW-w64 提供 `dlltool` / `windres`）：

```bash
cp .cargo/config.example.toml .cargo/config.toml   # 按本机路径修改 MinGW 配置
cargo build --release
```

**MSVC 工具链**：需安装 Visual Studio C++ 构建工具与 Windows SDK（将 `rc.exe` 加入 `PATH` 或设置环境变量 `AIRPLAY_RC`），详见 [MEDIA-CONTROLS.md](MEDIA-CONTROLS.md#构建)。

**打包安装程序**（需 [Inno Setup](https://jrsoftware.org/isinfo.php) 6.7 / 7 及简体中文语言文件）：

```bash
ISCC.exe installer/AirPlay3.iss
```

## 开源许可

- 主体代码与自绘皮肤图标以 [MIT](LICENSE) 协议开源。
- `APE`、`WavPack`、`Musepack` 解码器分别改写自 Monkey's Audio SDK、WavPack 参考库与 libmpcdec（BSD 许可）。
- `TAK`、`DTS` 解码器改写自 FFmpeg，对应目录 `src/audio/codec/tak/`、`src/audio/codec/dts/` 以 [LGPL 2.1+](LICENSE-LGPL-2.1.txt) 发布。详见 [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt)。

文档维护：lianzy
