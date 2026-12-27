<p align="center">
  <img src="docs/banner.webp" alt="Discratcher" width="100%">
</p>

<p align="center">
  <strong>Fully automatic calibration with a single disc, no photos needed | Burn 3D models and colour pictures into a DVD | Use and contribute community calibration data</strong>
</p>

<p align="center">
  English | <a href="README.zh-CN.md">简体中文</a>
</p>

<p align="center">
  <a href="https://github.com/POPCORNBOOM/Discratcher/actions/workflows/ci.yml"><img src="https://github.com/POPCORNBOOM/Discratcher/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--or--later-9045f9" alt="GPL-3.0-or-later"></a>
  <img src="https://img.shields.io/badge/platform-macOS%20%7C%20Windows%20%7C%20Linux-555" alt="Platform">
</p>

<p align="center">
  <a href="https://github.com/POPCORNBOOM/Discratcher/issues?q=label%3Acalibration"><img src="https://raw.githubusercontent.com/POPCORNBOOM/Discratcher/catalog/library.en.svg" alt="Calibration library: number of calibrations, contributors and last update" width="480"></a>
</p>

<p align="center">
  <img src="docs/carve.webp" alt="Preview in the app" height="300">
  &nbsp;
  <img src="docs/print.webp" alt="The burned disc" height="300">
</p>
<p align="center">
  <sub>Left: the preview in the app. Right: the result after a single automatic calibration.</sub>
</p>

<p align="center">
  <a href="https://www.bilibili.com/video/BV19i1BzwECE/"><img src="docs/video-cover.webp" alt="Watch the introduction on Bilibili" width="640"></a>
</p>
<p align="center">
  <sub>▶ Click to watch the introduction (Bilibili, in Chinese, 4:35)</sub>
</p>

<p align="center">
  <a href="https://github.com/POPCORNBOOM/Discratcher/releases/latest/download/Discratcher_macOS_AppleSilicon.dmg"><img src="docs/download/macos-arm.en.svg" alt="Download for macOS on Apple silicon" width="200"></a>
  <a href="https://github.com/POPCORNBOOM/Discratcher/releases/latest/download/Discratcher_macOS_Intel.dmg"><img src="docs/download/macos-intel.en.svg" alt="Download for macOS on Intel" width="200"></a>
  <a href="https://github.com/POPCORNBOOM/Discratcher/releases/latest/download/Discratcher_Windows_x64-setup.exe"><img src="docs/download/windows.en.svg" alt="Download for Windows" width="200"></a>
  <a href="https://github.com/POPCORNBOOM/Discratcher/releases/latest/download/Discratcher_Linux_amd64.AppImage"><img src="docs/download/linux.en.svg" alt="Download the Linux AppImage" width="200"></a>
</p>
<p align="center">
  <sub>Other formats (deb, rpm, msi) are on the <a href="https://github.com/POPCORNBOOM/Discratcher/releases/latest">latest release</a>.</sub>
</p>

> [!NOTE]
> Discratcher is at an early stage and **supports DVD and CD-R (CD-R patterns come out much fainter than on DVD)**. Blu-ray is not supported yet. The combinations tested so far are under [Platform support](#platform-support), and [issues](https://github.com/POPCORNBOOM/Discratcher/issues) are welcome. For CDs the more mature choice is [DiscImageStudio](https://github.com/JiaFeiMiao-K-Cat/DiscImageStudio).

## Features

<table>
  <tr>
    <td width="40%" valign="top">
      <h3>One disc, fully automatic calibration</h3>
      <p>Insert one blank disc and the rest is automatic: burning, measuring and solving, with no photos or extra hardware. It takes about 30 minutes, and the result covers every disc of the same model.</p>
    </td>
    <td width="60%"><img src="docs/feature-calibrate.en.webp" alt="Calibration page" width="100%"></td>
  </tr>
  <tr>
    <td width="40%" valign="top">
      <h3>Skip calibration entirely</h3>
      <p>If the community has calibrated your disc model, look it up by the code stamped on the inner ring and use it without spending a disc. Designer templates can be fetched from or submitted to the community too.</p>
    </td>
    <td width="60%"><img src="docs/feature-library.en.webp" alt="Library page" width="100%"></td>
  </tr>
  <tr>
    <td width="40%" valign="top">
      <h3>3D and colour on an ordinary DVD (experimental)</h3>
      <p>An ordinary burner and an ordinary DVD are enough to carve 3D models and colour images into the data side. Turn the disc and models show depth while images show colour through diffraction.</p>
    </td>
    <td width="60%"><img src="docs/hologram.gif" alt="Designer preview and burned disc" width="100%"></td>
  </tr>
  <tr>
    <td width="40%" valign="top">
      <h3>Deep patterns, steady burns</h3>
      <p>Dark bytes are capped and their runs broken up, keeping the pattern's contrast while preventing loss of tracking. Adjust the strength under Settings &gt; Burn protection.</p>
    </td>
    <td width="60%"><img src="docs/feature-protect.en.webp" alt="Burn protection in Settings" width="100%"></td>
  </tr>
</table>

The core logic does not depend on a window framework, and drive access is implemented per platform, so Discratcher is cross-platform.

## Quick start

1. Find your disc: enter the code printed on its inner ring and download the calibration.
2. Pick an image and press burn.
3. If your disc is not listed, calibrate it once (this uses up a disc), then share the result.
4. For 3D models or colour pictures: open Designer (experimental), start a new design, add models or pictures, and burn (DVD only).

With more than one drive attached, a drive picker appears on the page, and your choice is remembered.

## More from the designer

- **Video**: add an MP4, MOV or WebM, and the part you pick plays as the disc is tilted (in grey).
- **Depth**: select a picture and press "Give it depth"; it is raised into a relief that turns about its upright as the disc is tilted. The first use installs a depth model of about 95 MB. Pictures are worked on locally.
- **Export a render**: save the burned look, the design, or both together as a PNG of 1024 to 4096 px, or as a frame sequence across the tilt.

## MCP server

Turn on "MCP server" in Settings > MCP and models, press "Copy the setup prompt", and send it to an agent that speaks MCP (Claude Code, Cursor and others), which then sets itself up. It can read the open design, add and adjust pictures, videos, models, text, view groups, crops and lighting, look at renders, open and save designs, export an ISO, download and choose calibrations, and open the burn page. Every change to a design shows at once and can be undone. Each ability has a switch of its own. While an agent is at work, dots appear above the settings button; hover over them to see what it did.

> Note: The server listens on this computer only, turns away requests from web pages, and is off by default. While it is on, any program on this computer can connect. Renders and the design's contents are sent to the client you connect.

Community project (third-party): [discratcher-showcase](https://github.com/YuanApollo/discratcher-showcase) turns a design's simulated look into showcase videos, Motion Photos and Live Photos over MCP.

## Updates

The app looks for a new version at startup, or you can use Help → Check for updates. Updates are signature-checked and the app restarts after installing. On Linux, only the AppImage can update itself.

## Platform support

| Platform | Status |
| --- | --- |
| macOS + LG GUD1N | Tested |
| Other drives on macOS | Unverified |
| Windows 11 + LG GUD1N | Tested |
| Linux + TSSTcorp SU-208GB | Tested (requires `dvd+rw-tools` for DVD burning) |

| Disc | Status |
| --- | --- |
| DVD-R | Tested (CMC MAG. AM3) |
| DVD+R | Tested (VR5F16-01294) |
| DVD+RW | Tested (Unis, MKM A02, 14AA0412): a written disc is quick-erased before the burn |
| DVD-RW | Should work, unverified |
| CD-R | Tested: everything that works on DVD works, colour pictures and 3D models included, but comes out much fainter |
| CD-RW | Not supported: burns were unreliable in testing |
| Blu-ray, DVD-RAM, dual-layer DVD | Not supported |

## Build from source

```bash
pnpm install
pnpm tauri dev    # desktop app
pnpm dev          # UI only, with drive commands mocked
pnpm tauri build
cargo test -p disc-core --release
```

The core logic lives in `crates/disc-core` and does not depend on Tauri; `src-tauri` is only a command shell.

## Calibration library

Calibration data comes from issues labelled `calibration` in this repository. When they change, a workflow publishes them to the `catalog` branch: `index.json` holds only what searching needs (names, codes, ratings), so the app syncs it once and filters locally without touching the network per keystroke. Each calibration then gets its own `library/issue-<number>/` folder: `data.json` is the geometry, `ratings.json` maps an account to its score, and `media.json` lists the pictures dropped into the issue — fetched only when that one calibration is downloaded. Neither file needs an account, and the old `catalog.json` is still published for 0.1.4 and earlier.

- **Contribute**: you must burn a real disc with your calibration before sharing it. The app opens a pre-filled issue form, you confirm the submission on GitHub, and the app stores no token. You can drop the source image and a photo of the result into the form; once submitted, it is published and the issue is closed for you.
- **Rate**: after burning with someone else's calibration, you can give it 1–5 stars, also through a pre-filled issue (label `rating`). Only an account's latest vote on each calibration counts.
- **Review**: adding the `verified` label makes a calibration searchable within minutes. The bot closes an issue once it is published; a closed issue stays in the library, and deleting it withdraws the calibration.

## Translation

UI text lives in `src/i18n/locales/`, one JSON file per language. Simplified Chinese and English are available today.

To add a language, copy `zh-CN.json`, rename it to the language code (for example `ja.json`), set `_name` to the language's own name, and translate the other values. The file then appears under Help → Language, and missing entries fall back to Simplified Chinese. Code reads text with `t('key')`; keep placeholders such as `{name}` as they are.

## Plugin system

Discratcher supports third-party extensions through a declarative **Schema v1 (`apiVersion: 1`)** manifest (`discratcher-plugin.json`) and a loopback-only **Local HTTP Bridge** (`127.0.0.1:47821`), keeping `crates/disc-core` untouched and falling back seamlessly to built-in upstream behaviour whenever no plugins are enabled.

- **Extension hooks**: host app integration (`hostApp`, `actions`), custom `fileImporters`, `holoSolver` RPC/ISO workers, OS-scoped `burnBackend` providers, and declarative `uiPanels` in Designer.
- **Install & manage**: open **Settings → Plugins** and enter a GitHub `owner/repo`, a direct `.zip` URL, or a local folder / archive. When installing from GitHub, platform-matching Release `.zip` assets are preferred before falling back to the repository zipball.
- **Specification**: [Plugin Specification (English)](docs/PLUGIN_SPEC.md) | [插件规范 (简体中文)](docs/PLUGIN_SPEC.zh-CN.md).

Reference open-source (`GPL-3.0-or-later`) companion plugins:

| Repository | Role |
| --- | --- |
| [`discratcher-holo-solver-plugin`](https://github.com/whoiswei114514/discratcher-holo-solver-plugin) | Joint multi-frame sequence solver, Uniform & Adaptive Hogel, radial strips, advisor & headless preview |
| [`discratcher-win-burner-plugin`](https://github.com/whoiswei114514/discratcher-win-burner-plugin) | Windows direct-SCSI DVD-R DAO burn backend |
| [`discratcher-calibration-enhancer`](https://github.com/whoiswei114514/discratcher-calibration-enhancer) | Calibration enhancer: toggleable angle correction, outlier filtering, geometry/twist trim & burn safeguards |
| [`discratcher-mcp-plugin`](https://github.com/whoiswei114514/discratcher-mcp-plugin) | MCP server for AI agent automation & plugin management |
| [`discratcher-blender-bridge`](https://github.com/whoiswei114514/discratcher-blender-bridge) | Blender add-on, `.blend` importer & live scene sync |
| [`discratcher-koikatsu-bridge`](https://github.com/whoiswei114514/discratcher-koikatsu-bridge) | Koikatsu Sunshine (`CharaStudio`) BepInEx sequence bridge |

## Technical notes

Discratcher exists to make calibration simpler for DVD-R image burning, with the same graphical app on macOS, Windows and Linux. The measuring method comes from the published approaches of [disc-probe](https://github.com/Ashley-QwQ/disc-probe) and [discprobe-macos](https://github.com/NaiveTomcat/discprobe-macos).

<details>
<summary><strong>Problems hit while measuring discs</strong></summary>

- On macOS, some USB drives (such as the LG GUD1N) reject the MMC interface and cannot be opened. The app now falls back to the SCSITask user client.
- The default range covered only 3%–85% of the disc, leaving about 340,000 outer sectors unmeasured. The range is now 2%–96% (25.29–56.91 mm), and the constant-pitch residual is about 2.9° peak to peak beyond 44 mm, with about 2.0° of variation at 25–31 mm too (one 56-rung run on one drive and one disc).
- Preset export fitted ideal constant-pitch points rather than measurements, so the cubic coefficient always stayed near 0. The fit now uses the measured unwrapped angles directly, lowering the whole-disc residual RMS from 0.715° to 0.402°.
- The default total sector count was 2,298,496, which is 3,392 more than a DVD-R's actual 2,295,104 and makes the outer diameter about 0.035 mm too large. It now holds the actual value.
- Burned discs with no file system could not be opened because the exclusive lock was unavailable (0xE00002D5). Reads now go through `/dev/rdiskN` with `F_NOCACHE`, which needs no exclusive access.

</details>

<details>
<summary><strong>Problems hit while burning images</strong></summary>

- Dark pixels were filled with continuous `0xA5`, which drives cannot sustain. With large black areas the laser stays at full duty cycle for too long, trips the write power calibration protection, and reports a write error at around 15%, ruining the disc.
- Inverting the background is not enough either. With thick black lines, 99.7% of a sector is continuous `0xA5`, so the drive loses the pre-groove tracking, writes bad blocks, and jumps 179 sectors ahead along the spiral. Sectors span different fractions of a turn on the inner and outer tracks, so after the jump the whole image twists by about 2.4 extra turns.
- The cap is 65% dark bytes by default with runs broken up; tests require runs of at most 3.

</details>

## Prior work and acknowledgements

Measuring sector angles from read timing did not start here. The acknowledgements of [disc-probe](https://github.com/Ashley-QwQ/disc-probe) collect the earlier work:

- DPM (Data Position Measurement) in disc copy protection;
- a 2025 redump forum discussion on timing a full turn by re-reading one sector with FUA;
- Philips patent US7538787B2, a method of writing a label on an optical disc.

This project builds on these open source works:

- [disc-probe](https://github.com/Ashley-QwQ/disc-probe) (GPL-3.0-or-later): the open source implementation of read-timing calibration. Discratcher's step-by-step measurement, spindle settling and some constants draw on it.
- [discprobe-macos](https://github.com/NaiveTomcat/discprobe-macos) (GPLv3): the macOS port of disc-probe. Its public data serves as a test reference here.
- [DiscImageStudio](https://github.com/JiaFeiMiao-K-Cat/DiscImageStudio) (GPL-3.0-or-later): the spiral model and encoding for data-side images draw on it.

Thanks to the authors of these projects, and to everyone who reported measurements to them.

## License

Copyright (C) 2026 Yigu Wang

This program is free software: you can redistribute it and/or modify it under the terms of the GNU General Public License as published by the Free Software Foundation, either version 3 of the License, or (at your option) any later version. It is distributed in the hope that it will be useful, but WITHOUT ANY WARRANTY, without even the implied warranty of MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See [LICENSE](LICENSE) and [NOTICE](NOTICE). SPDX: `GPL-3.0-or-later`.

## Star History

<a href="https://www.star-history.com/?repos=popcornboom%2Fdiscratcher&type=date&legend=top-left">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=popcornboom/discratcher&type=date&theme=dark&legend=top-left" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=popcornboom/discratcher&type=date&legend=top-left" />
   <img alt="Star History Chart" src="https://api.star-history.com/chart?repos=popcornboom/discratcher&type=date&legend=top-left" />
 </picture>
</a>
