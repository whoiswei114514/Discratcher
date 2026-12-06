# Third-Party Notices

Discratcher (`GPL-3.0-or-later`) distributes or invokes the following standalone third-party free/open-source component alongside the application:

## dvd+rw-tools (`growisofs`)

- **Component**: `growisofs.exe` (built from `dvd+rw-tools` version `7.1`)
- **Copyright**: Andy Polyakov `<appro@fy.chalmers.se>`
- **License**: GNU General Public License, Version 2 (GNU GPL v2)
- **License Text**: Included in `licenses/dvd+rw-tools-GPL-2.0.txt` (and `third_party/dvd+rw-tools/LICENSE` in the source repository)
- **Upstream Homepage**: http://fy.chalmers.se/~appro/linux/DVD+RW/
- **Win32/Win64 Source Origin**: https://github.com/vt-idiot/dvd-rw-tools-windows
- **Corresponding Source & Modifications**: Complete source code and dated modifications (`2026-12-06`) are included in the Discratcher source repository under `third_party/dvd+rw-tools/` (see `third_party/dvd+rw-tools/README-DISCRATCHER.md`).
- **Integration Boundary**: On Windows, `growisofs.exe` is compiled and packaged strictly as an independent standalone executable invoked by Discratcher via command-line arguments and standard pipes (`stdout`/`stderr`), without linking into `discratcher.exe`.
