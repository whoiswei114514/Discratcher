<p align="center">
  <img src="docs/banner.webp" alt="Discratcher" width="100%">
</p>

<p align="center">
  <strong>一张光盘，全自动标定，无需拍照｜把 3D 模型和彩色图片刻进 DVD｜使用/贡献社区标定数据</strong>
</p>

<p align="center">
  <a href="README.md">English</a> | 简体中文
</p>

<p align="center">
  <a href="https://github.com/POPCORNBOOM/Discratcher/actions/workflows/ci.yml"><img src="https://github.com/POPCORNBOOM/Discratcher/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--or--later-9045f9" alt="GPL-3.0-or-later"></a>
  <img src="https://img.shields.io/badge/platform-macOS%20%7C%20Windows%20%7C%20Linux-555" alt="Platform">
</p>

<p align="center">
  <a href="https://github.com/POPCORNBOOM/Discratcher/issues?q=label%3Acalibration"><img src="https://raw.githubusercontent.com/POPCORNBOOM/Discratcher/catalog/library.zh.svg" alt="标定库：标定数量、贡献者人数和更新时间" width="480"></a>
</p>

<p align="center">
  <img src="docs/carve.webp" alt="软件里的预览" height="300">
  &nbsp;
  <img src="docs/print.webp" alt="刻出来的盘" height="300">
</p>
<p align="center">
  <sub>左：软件里的预览。右：单次自动标定后刻录的结果。</sub>
</p>

<p align="center">
  <a href="https://www.bilibili.com/video/BV19i1BzwECE/"><img src="docs/video-cover.webp" alt="在哔哩哔哩观看介绍视频" width="640"></a>
</p>
<p align="center">
  <sub>▶ 点击观看介绍视频（哔哩哔哩，4 分 35 秒）</sub>
</p>

<p align="center">
  <a href="https://github.com/POPCORNBOOM/Discratcher/releases/latest/download/Discratcher_macOS_AppleSilicon.dmg"><img src="docs/download/macos-arm.zh.svg" alt="下载 macOS Apple 芯片版" width="200"></a>
  <a href="https://github.com/POPCORNBOOM/Discratcher/releases/latest/download/Discratcher_macOS_Intel.dmg"><img src="docs/download/macos-intel.zh.svg" alt="下载 macOS Intel 版" width="200"></a>
  <a href="https://github.com/POPCORNBOOM/Discratcher/releases/latest/download/Discratcher_Windows_x64-setup.exe"><img src="docs/download/windows.zh.svg" alt="下载 Windows 版" width="200"></a>
  <a href="https://github.com/POPCORNBOOM/Discratcher/releases/latest/download/Discratcher_Linux_amd64.AppImage"><img src="docs/download/linux.zh.svg" alt="下载 Linux AppImage" width="200"></a>
</p>
<p align="center">
  <sub>deb、rpm、msi 等其他格式见 <a href="https://github.com/POPCORNBOOM/Discratcher/releases/latest">最新版本</a>。</sub>
</p>

> [!NOTE]
> Discratcher 还在早期阶段，目前**支持 DVD 和 CD-R（CD-R 图案比 DVD 淡很多）**，暂不支持蓝光。实测过的组合见下方[支持情况](#平台支持)，遇到问题欢迎[提 Issue](https://github.com/POPCORNBOOM/Discratcher/issues)。CD 更成熟的选择是 [DiscImageStudio](https://github.com/JiaFeiMiao-K-Cat/DiscImageStudio)。

## 特性

<table>
  <tr>
    <td width="40%" valign="top">
      <h3>一张光盘，全自动标定</h3>
      <p>放入一张空白盘，刻录、测量、求解全部自动完成，无需拍照或额外设备。全程约 30 分钟，结果适用于同型号全部盘片。</p>
    </td>
    <td width="60%"><img src="docs/feature-calibrate.zh.webp" alt="标定页" width="100%"></td>
  </tr>
  <tr>
    <td width="40%" valign="top">
      <h3>同型号免标定</h3>
      <p>社区已标定的型号，按盘片内圈的压印编号检索即可下载使用，无需消耗盘片。设计器模板同样可从社区模板库获取与投稿。</p>
    </td>
    <td width="60%"><img src="docs/feature-library.zh.webp" alt="标定库页" width="100%"></td>
  </tr>
  <tr>
    <td width="40%" valign="top">
      <h3>普通 DVD 上的 3D 与彩色（实验）</h3>
      <p>普通刻录光驱、普通 DVD，即可在数据面刻出 3D 模型与彩色图像。转动盘片时，模型呈现立体效果，图像经衍射显色。</p>
    </td>
    <td width="60%"><img src="docs/hologram.gif" alt="设计器预览与刻录效果" width="100%"></td>
  </tr>
  <tr>
    <td width="40%" valign="top">
      <h3>刻得深，也刻得稳</h3>
      <p>自动限制暗字节占比并打散连续暗字节，在保留图案对比度的同时防止循迹失锁。强度可在「设置 &gt; 刻录保护」中调整。</p>
    </td>
    <td width="60%"><img src="docs/feature-protect.zh.webp" alt="设置页的刻录保护" width="100%"></td>
  </tr>
</table>

核心逻辑不依赖窗口框架，光驱接入按平台分开实现，所以能跨平台。

## 快速开始

1. 查找光盘：输入内圈印制的编号，下载标定数据。
2. 选择图片，开始刻录。
3. 未收录的盘型需要标定一次（会消耗一张光盘），完成后可以分享结果。
4. 刻录 3D 模型或彩色图片：打开「设计器（实验）」，新建设计，添加模型或图片后刻录（目前只支持 DVD）。

接了多台光驱时，页面上会出现光驱选择框，选中的光驱会被记住。

## 设计器的更多用法

- **视频**：添加一段 MP4、MOV 或 WebM，截取的画面会随盘片倾斜播放（灰度）。
- **立体视差**：选中一张图片，点「生成立体视差」，图片会按远近变成浮雕，随盘片倾斜绕纵轴旋转。首次使用需安装约 95 MB 的深度模型，图片只在本机处理。
- **导出渲染图**：把刻录效果、设计图或两者的合成图导出为 1024 至 4096 像素的 PNG，也可以导出一组随倾斜变化的序列帧。

## MCP 服务器

在「设置 > MCP 与模型」打开「MCP 服务器」，点「复制配置提示词」，发给支持 MCP 的 Agent（Claude Code、Cursor 等），让它自己完成配置。Agent 可以读取当前设计，添加和调整图片、视频、模型、文字、观察组、裁剪和光照，看到渲染结果，也可以打开和保存设计、导出 ISO、下载和选用标定、打开刻录页；对设计的每次修改都会立即显示，可以撤销。各项能力有自己的开关。Agent 操作时，侧栏设置按钮上方会出现点阵，悬停可以查看操作记录。

> 注意：服务只监听本机，拒绝来自网页的请求，默认关闭；打开期间，本机上的程序都可以连接。渲染图和设计内容会发送给你所连接的客户端。

社区项目（第三方维护）：[discratcher-showcase](https://github.com/YuanApollo/discratcher-showcase)，通过 MCP 把设计的模拟效果导出为展示视频、动态照片和实况照片。

## 更新

应用启动后会检查新版本，也可以在「帮助 → 检查更新」手动检查。更新包经过签名校验，安装后自动重启。Linux 只有 AppImage 版本支持应用内更新。

## 平台支持

| 平台 | 状态 |
| --- | --- |
| macOS + LG GUD1N | 已实测 |
| 其他 macOS 光驱 | 未验证 |
| Windows 11 + LG GUD1N | 已实测 |
| Linux + TSSTcorp SU-208GB | 已实测（刻录 DVD 需安装 `dvd+rw-tools`） |

| 光盘 | 状态 |
| --- | --- |
| DVD-R | 已实测（CMC MAG. AM3） |
| DVD+R | 已实测（VR5F16-01294） |
| DVD+RW | 已实测（紫光 Unis，MKM A02，14AA0412）：写过的盘刻录前会先快速擦除 |
| DVD-RW | 应该可用，未验证 |
| CD-R | 已实测：DVD 上能用的功能都能用，包括彩色图像与 3D 模型，但图案比 DVD 淡很多 |
| CD-RW | 不支持：实测刻不稳定 |
| 蓝光、DVD-RAM、双层 DVD | 暂不支持 |

## 从源码构建

```bash
pnpm install
pnpm tauri dev    # 桌面应用
pnpm dev          # 只开界面，光驱相关命令用 mock 代替
pnpm tauri build
cargo test -p disc-core --release
```

核心逻辑在 `crates/disc-core`，不依赖 Tauri；`src-tauri` 只是命令外壳。

## 标定库

标定数据来自本仓库带 `calibration` 标签的 Issue。Issue 变化时，工作流把它们发布到 `catalog` 分支：`index.json` 只有搜索要用的字段（名字、编号、评分），应用同步一次就能在本地过滤，输入时不用再联网；每份标定各占一个 `library/issue-<编号>/` 目录，`data.json` 是几何参数，`ratings.json` 是「账号 → 分数」的字典，`media.json` 是 Issue 里贴的图片地址——只有真的下载那一份时才会取它。两种文件都不需要账号。旧的 `catalog.json` 仍在发布，留给 0.1.4 及更早的版本。

- **贡献**：标定参数须先完成一次实际刻录才能分享。应用会打开填好的 Issue 表单，提交由你在 GitHub 上确认，应用不存任何 token。表单里可以拖入原图和效果图；提交后同步进标定库，Issue 随即自动关闭。
- **评分**：用别人的标定刻完后可以打 1–5 星，同样是一个预填的 Issue（标签 `rating`）。每个账号对每份标定只算最后一票。
- **审核**：给 Issue 加 `verified` 标签后，几分钟内就能搜到。Issue 同步进标定库后由机器人自动关闭，关着也照样在库里；要下架就删掉 Issue。

## 翻译

界面文案在 `src/i18n/locales/`，一个语言一个 JSON 文件，目前有简体中文和英文。

要加一种语言：复制 `zh-CN.json`，改名为语言代码（比如 `ja.json`），把 `_name` 改成这种语言的自称，再翻译其余的值。文件放进去就会出现在「帮助 → 语言」里，缺的条目会回退到简体中文。代码里用 `t('key')` 取文案，`{name}` 这样的占位符保持原样。

## 插件系统

Discratcher 通过声明式 **Schema v1（`apiVersion: 1`）**清单（`discratcher-plugin.json`）与仅限本机回环的 **本地 HTTP 桥接**（`127.0.0.1:47821`）支持外部扩展，完全保持 `crates/disc-core` 原样，在未安装或未启用插件时自动平滑回退到内置行为。

- **扩展能力**：支持宿主程序探测与联动（`hostApp`、`actions`）、自定义文件导入器（`fileImporters`）、自定义光学求解与预览 Worker（`holoSolver`）、平台刻录后端（`burnBackend`）以及声明式设计器参数面板（`uiPanels`）。
- **安装与管理**：在「设置 → 插件」中输入 GitHub `owner/repo`、`.zip` 下载链接或选择本地目录/压缩包即可安装；从 GitHub 安装时优先拉取匹配当前系统与架构的 Release `.zip` 资产。
- **规范文档**：[插件规范（简体中文）](docs/PLUGIN_SPEC.zh-CN.md) | [Plugin Specification (English)](docs/PLUGIN_SPEC.md)。

独立维护的开源参考插件（`GPL-3.0-or-later`）：

| 仓库 | 功能定位 |
| --- | --- |
| [`discratcher-holo-solver-plugin`](https://github.com/whoiswei114514/discratcher-holo-solver-plugin) | 多帧联合求解、Uniform / 自适应 Hogel、径向条纹、光学顾问与无头预览 |
| [`discratcher-win-burner-plugin`](https://github.com/whoiswei114514/discratcher-win-burner-plugin) | Windows 直接 SCSI DVD-R DAO 刻录后端 |
| [`discratcher-calibration-enhancer`](https://github.com/whoiswei114514/discratcher-calibration-enhancer) | 标定增强：可开关角度修正、异常阶剔除、几何/扭曲微调与安全刻录默认值 |
| [`discratcher-mcp-plugin`](https://github.com/whoiswei114514/discratcher-mcp-plugin) | 面向 AI 智能体的 MCP 自动化与插件管理服务端 |
| [`discratcher-blender-bridge`](https://github.com/whoiswei114514/discratcher-blender-bridge) | Blender 扩展、`.blend` 文件导入与实时同步 |
| [`discratcher-koikatsu-bridge`](https://github.com/whoiswei114514/discratcher-koikatsu-bridge) | 恋活 Sunshine（`CharaStudio`）BepInEx 序列导出联动 |

## 技术笔记

Discratcher 的目标是让 DVD-R 刻图的标定更简单，并在 macOS、Windows 和 Linux 上提供统一的图形界面。测量原理来自 [disc-probe](https://github.com/Ashley-QwQ/disc-probe) 和 [discprobe-macos](https://github.com/NaiveTomcat/discprobe-macos) 公开的做法。

<details>
<summary><strong>测光盘时踩到的问题</strong></summary>

- 部分 USB 光驱（如 LG GUD1N）在 macOS 上拒绝 MMC 接口，导致设备无法打开。现在回退到 SCSITask 用户客户端接口。
- 原默认测量范围仅为盘面的 3%–85%，最外圈约 34 万个扇区未被覆盖。范围已扩大到 2%–96%（25.29–56.91 mm），并确认恒定轨距模型的残差在 44 mm 以外峰峰值约 2.9°，内圈 25–31 mm 也有约 2.0° 的起伏（一次 56 阶实测，同一台光驱和同一张盘）。
- 原导出流程拟合的是理想恒定轨距点而非实测点，导致三次系数始终接近 0。现在直接拟合实测解包裹角，整盘残差 RMS 从 0.715° 降至 0.402°。
- 原默认总扇区数为 2,298,496，比 DVD-R 实际的 2,295,104 多 3,392，使外径偏大约 0.035 mm。已修正为实际值。
- 已刻录且没有文件系统的光盘，会因无法取得独占锁而打开失败（0xE00002D5）。现在改读 `/dev/rdiskN` 并启用 `F_NOCACHE`，无需独占访问。

</details>

<details>
<summary><strong>刻图时踩到的问题</strong></summary>

- 暗像素以连续的 `0xA5` 填充时，光驱无法稳定写入。原图含大面积黑色时，激光长时间处于满占空比，触发写入功率校准保护，在进度约 15% 时报写入错误，光盘随之报废。
- 反转底色不够用。线条较粗时，单个扇区内连续 `0xA5` 的占比可达 99.7%，光驱会丢失预刻槽寻迹并写出坏块，同时沿螺旋轨道向前跳过 179 个扇区。由于内外圈每扇区对应的圈数不同，跳轨后整幅图像会额外扭转约 2.4 圈。
- 暗字节占比现在有上限（默认 65%），连续的暗字节会被打散，测试要求最长连续不超过 3 个。

</details>

## 前人工作与致谢

用读取计时测扇区角度并不是这里首创。[disc-probe](https://github.com/Ashley-QwQ/disc-probe) 的致谢整理了更早的工作：

- 光盘防拷里的 DPM（Data Position Measurement）；
- redump 论坛 2025 年关于用 FUA 重读同一扇区测一整圈时间的讨论；
- 飞利浦专利 US7538787B2《在光盘上写入标签的方法》。

本项目建立在这些开源工作之上：

- [disc-probe](https://github.com/Ashley-QwQ/disc-probe)（GPL-3.0-or-later）：读取计时标定的开源实现。Discratcher 的逐级测量、主轴稳定判断和部分常量参考了它的实现。
- [discprobe-macos](https://github.com/NaiveTomcat/discprobe-macos)（GPLv3）：disc-probe 的 macOS 移植。它的公开数据用作本项目的测试对照。
- [DiscImageStudio](https://github.com/JiaFeiMiao-K-Cat/DiscImageStudio)（GPL-3.0-or-later）：数据面刻图的螺旋模型和编码参考了它。

感谢这些项目的作者，也感谢向它们报告实测结果的用户。

## 许可

Copyright (C) 2026 Yigu Wang

本程序是自由软件：你可以按照自由软件基金会发布的 GNU 通用公共许可证（第 3 版，或任何更新的版本）重新发布和修改它。发布本程序是希望它有用，但不提供任何担保，包括适销性或特定用途适用性的隐含担保。详见 [LICENSE](LICENSE) 和 [NOTICE](NOTICE)。SPDX：`GPL-3.0-or-later`。

## Star History

<a href="https://www.star-history.com/?repos=popcornboom%2Fdiscratcher&type=date&legend=top-left">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=popcornboom/discratcher&type=date&theme=dark&legend=top-left" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=popcornboom/discratcher&type=date&legend=top-left" />
   <img alt="Star History Chart" src="https://api.star-history.com/chart?repos=popcornboom/discratcher&type=date&legend=top-left" />
 </picture>
</a>
