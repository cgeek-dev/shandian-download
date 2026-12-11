<div align="center">

<img src="docs/images/icon.png" width="88" alt="闪电全能下载">

# 闪电全能下载 · Windows 版

**下载文件、网盘资源和视频合集，也能批量生成双语字幕、导出带字幕的视频。**

[![Windows 版 0.2.52](https://img.shields.io/badge/Windows%20%E7%89%88-0.2.52-795EA7)](https://github.com/cgeek-dev/shandian-download/releases/tag/v0.2.52-windows)
[![实测 Windows 10 和 11](https://img.shields.io/badge/%E5%AE%9E%E6%B5%8B-Windows%2010%20%2F%2011%20x64-2563A6)](windows/README.md#已验证环境)
[![随包扩展支持 Chrome 和 Edge](https://img.shields.io/badge/%E9%9A%8F%E5%8C%85%E6%89%A9%E5%B1%95-Chrome%20%2F%20Edge-327474)](#安装与更新)
[![界面语言为简体中文](https://img.shields.io/badge/%E7%95%8C%E9%9D%A2-%E7%AE%80%E4%BD%93%E4%B8%AD%E6%96%87-566478)](windows/README.md#已验证环境)
[![GPL-3.0 许可证](https://img.shields.io/badge/License-GPL--3.0-566478)](LICENSE)

**[下载 Windows 版](https://github.com/cgeek-dev/shandian-download/releases/tag/v0.2.52-windows)**　·　[下载 macOS 版](https://github.com/chenmozhe008/shandian-download/releases/latest)　·　[批量 AI 字幕](#批量生成-ai-字幕)　·　[界面展示](#界面展示)　·　[播放与字幕](#播放与字幕)　·　[下载来源](#能下载什么)　·　[安装与更新](#安装与更新)　·　[版本记录](https://github.com/cgeek-dev/shandian-download/blob/v0.2.52-windows/windows/CHANGELOG.md)

</div>

## 批量生成 AI 字幕

把视频文件夹拖进「生成字幕」，闪电会识别其中的视频、按集号排列并组成合集，再批量生成或翻译字幕。有现成字幕可以直接翻译，没有字幕也能从原声音轨转写。

<p align="center">
  <img src="docs/images/windows-subtitle-batch.png" width="1000" alt="闪电全能下载 Windows 的生成字幕页：拖入文件夹后展开 5 个视频的合集，前两集已生成中英字幕，第三集正在翻译至 41%，最后两集排队中">
  <br><sub>0.2.52 版界面 · 演示任务与原创封面</sub>
</p>

- **批量导出带字幕的视频：** 多选后一起导出，也可在生成字幕时选「生成后导出视频」。
- **本地模型：** 可用 **Ollama** 和 **llama.cpp** 处理字幕翻译和复审。
- **第三方 AI：** 在设置中可配置 DeepSeek、Kimi、通义千问、豆包、智谱 GLM、OpenAI、Gemini、小米 MiMo、Claude，以及其他 OpenAI 兼容服务。

## 界面展示

### 下载队列

直链、网盘文件和视频合集在同一个窗口管理。任务卡片显示来源、进度和速度，支持暂停和继续。

<p align="center">
  <img src="docs/images/windows-queue.png" width="1000" alt="浅色 Windows 下载界面，显示速度曲线、YouTube 合集、哔哩哔哩、百度网盘、Pixabay 和爱给任务">
</p>

### 合集文件抽屉

点开合集可看每个文件的封面、进度、大小和字幕。用 Ctrl、Shift 或框选选择多个文件，再从右键菜单执行可用操作。

<p align="center">
  <img src="docs/images/windows-collection.png" width="1000" alt="浅色 Windows 合集文件抽屉，每一集显示独立封面、字幕状态、进度和大小">
  <br><sub>两张截图均使用演示任务</sub>
</p>

## 播放与字幕

| 功能 | 怎么用 |
| --- | --- |
| **补齐合集字幕** | 新建视频下载时选字幕语言。已完成的合集可一键补齐缺失字幕，也可在抽屉里多选分集，按需重新获取。 |
| **调整字幕样式** | 点击已完成任务的字幕标记，边预览边调中英字幕字号、字体、颜色、描边、背景和离底部的距离。可以保存、导入或导出预设，也可以给多个视频统一套用。可将支持的 SRT、VTT 转成 ASS 并保留原件。 |
| **AI 润色与翻译** | 可用本机 Ollama、llama.cpp 或第三方 AI 润色中文字幕，也可将仅有的外语字幕翻译成中文。支持批量处理和恢复原字幕。 |
| **本地音频试听** | 在已完成任务的文件抽屉点播放，查看波形、当前进度和总时长，拖动进度定位。支持单曲播放、单曲循环、顺序播放、列表循环与随机播放。 |
| **视频播放** | 点击卡片或分集的播放按钮，用本机播放器打开已下载的视频。支持的种子或磁力任务也能边下边播。 |

### 文件抽屉内试听

<p align="center">
  <img src="docs/images/windows-audio-playback.png" width="1000" alt="Windows 的音频文件抽屉正在试听 Pixabay 批量下载的音频，显示文件大小、波形、进度和播放模式">
</p>

### AI 字幕服务

在「设置 → 视频网站工具 → AI 字幕服务」选择本地服务或第三方服务，并配置需要的模型及 API Key。可刷新账号模型列表，也可手填模型 ID。使用第三方服务时，字幕文本会发送给该服务商，并可能按用量计费。

复审时可查看单句的时间码、原文、初译和未通过原因，只重试或手改这句，不用整集重跑。已有字幕可以保留或恢复。

### 字幕样式与预览

<p align="center">
  <img src="docs/images/windows-subtitle-style.png" width="530" alt="Windows 字幕样式窗口，在视频封面上预览中英双语字幕，并调整字体、字号、颜色、阴影和位置">
  <br><sub>截图使用演示任务</sub>
</p>

## 安装与更新

| 版本 | 怎么用 |
| --- | --- |
| **安装版** | 下载并运行[安装版 EXE](https://github.com/cgeek-dev/shandian-download/releases/download/v0.2.52-windows/Shandian-0.2.52-Windows-x64-setup.exe)。安装后在「设置 → 关于」可检查和安装更新，发现新版时右下角也会提示。 |
| **便携版** | 下载并完整解压[便携版 ZIP](https://github.com/cgeek-dev/shandian-download/releases/download/v0.2.52-windows/Shandian-0.2.52-Windows-x64-Portable.zip)，再运行「闪电全能下载.exe」。包内附有便携版工具。 |
| **浏览器扩展** | 需要完整下载能力时，请在「设置 → 浏览器扩展」按指引，在实际使用的 Chrome 或 Edge 加载随包扩展。商店版无法连接 Windows 版。 |

浏览器或安全软件有时会提示新发布的安装包。请从[正式发布页](https://github.com/cgeek-dev/shandian-download/releases/tag/v0.2.52-windows)下载，并按[SHA256SUMS.txt](https://github.com/cgeek-dev/shandian-download/releases/download/v0.2.52-windows/SHA256SUMS.txt)核对文件。想免安装使用，可选同一发布页的便携 ZIP，完整解压到独立文件夹后运行。

## 能下载什么

| 来源 | 使用方式 |
| --- | --- |
| **文件和种子** | 粘贴 HTTP/HTTPS、磁力或 ed2k 链接，也可以把 `.torrent` 种子文件直接拖进闪电主窗口。下载中可看速度和分文件进度，按需暂停或继续。 |
| **视频和合集** | 支持 YouTube、哔哩哔哩、抖音、小红书、快手、微博、西瓜视频、Vimeo、X、新片场等来源，Facebook 视频分享链接和 Instagram Reels 也可直接粘贴到「新建下载」，或从对应网页使用扩展。YouTube 和哔哩哔哩可选分集，支持的资源可下载字幕。 |
| **素材和文档** | 在 Pixabay、爱给查找素材并勾选批量下载；光厂支持网页悬浮按钮取链，爱给可先试听支持的音频。轻雀文档可批量选择附件，飞书原件下载依赖账号和文档权限。 |
| **网盘里的文件** | 百度网盘、夸克、UC、阿里云盘、123 云盘、天翼、移动、迅雷和光鸭等提供网页入口。在网盘里选好文件，再用扩展交给闪电。 |
| **百度网盘分享** | 直接提交分享链接，按提示授权并选择可下载的文件。使用转存方式时，可开启校验后清理本次网盘转存。 |
| **网页音视频和字幕** | 扩展可接管浏览器下载、提供悬停下载按钮，也可扫描当前网页的链接、音视频和字幕。资源播放时才出现的，可以开启当前标签页的播放侦测。 |
| **软件和公开文件** | 可提交 GitHub、Hugging Face 等站点提供的下载地址，部分公开文件支持使用镜像加速。 |

具体下载入口和可用资源取决于站点、浏览器登录状态和文件权限。

## 管理下载

- **批量任务按一条管理。** 视频合集和网站批量文件可展开查看各项进度。支持多选、框选及右键批量操作，下载中、已完成和历史可查看对应任务。
- **下载前检查重复和同名。** 新建任务时可查看已有任务，保存位置有冲突时按提示选择处理方式。
- **继续已有下载。** 已暂停的下载可继续。部分网盘链接过期后可重新取链，确认对应原文件后接着下载。
- **控制下载节奏。** 可设置并发和下载限速。视频文件完成后会释放下载名额，后续字幕处理继续进行。
- **下载时保持唤醒。** 开启后有下载进行时阻止系统睡眠，下载空闲后释放。

## 用 AI 工具管理下载

在「设置 → AI 工具」复制 Codex 或通用 JSON 配置，把本机闪电接到支持 MCP 的工具。连接后可提交下载、查看进度、暂停和继续。

## 源码与许可证

Windows 源码在 `windows/`。桌面程序使用 **Rust / Tauri / WebView2**，随包扩展使用 **JavaScript**。下载内核使用 Gopeed，视频来源使用 yt-dlp 等工具。

[Windows 问题反馈](https://github.com/cgeek-dev/shandian-download/issues/new/choose) · [0.2.52 源码与构建](https://github.com/cgeek-dev/shandian-download/blob/v0.2.52-windows/windows/README.md) · [已合并的 Windows PR](https://github.com/chenmozhe008/shandian-download/pull/2) · [GPL-3.0 许可证](LICENSE)
