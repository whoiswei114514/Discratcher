# dvd+rw-tools 7.1 (growisofs) — Discratcher Vendored Source

- **Upstream Author**: Andy Polyakov `<appro@fy.chalmers.se>`
- **Upstream Homepage**: http://fy.chalmers.se/~appro/linux/DVD+RW/
- **Win32/Win64 Port Source**: https://github.com/vt-idiot/dvd-rw-tools-windows (dvd+rw-tools 7.1)
- **License**: GNU General Public License version 2 (see [`LICENSE`](LICENSE))

## Build Instructions (Windows x64)

Built as a standalone static executable (`growisofs.exe`) with MinGW-w64 (`gcc` / `g++`) via:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-growisofs-win.ps1
```

`growisofs.exe` is executed by Discratcher solely as an external CLI subprocess over pipes (`-dvd-compat ... -Z <drive>:=<iso>`), keeping it strictly separate from `discratcher.exe` in compliance with GPL-2.0 and GPL-3.0-or-later aggregation terms.

## Discratcher Modifications Changelog (2026-12-06)

Pursuant to GNU GPL v2 Section 2(a), the following minimal Windows x64 compatibility and robustness patches were applied on **2026-12-06**:

1. **`growisofs.c`** (2026-12-06):
   - Included `<stdint.h>` / `<inttypes.h>`, updated `LLD` to `PRId64`, fixed Win64 `%.*s` / `%lu` format casts (`-Wformat=2`-clean), and updated `ioctl_fd` / `fumount(intptr_t)` from 32-bit `long`/`int` to `intptr_t` for LP64/LLP64 64-bit Windows `HANDLE` safety.
   - Defaulted `_WIN32_WINNT` to `0x0600` when unset.
   - Fixed operator precedence bug (`|` vs `?:`) in `open64_zero()`, used `FILE_FLAG_SEQUENTIAL_SCAN` / `FILE_FLAG_WRITE_THROUGH` directly (avoiding `FILE_FLAG_NO_BUFFERING` sector-alignment failures on odd-sector ISOs/`NUL:`), and added UTF-8 -> UTF-16 (`MultiByteToWideChar` with `CP_ACP` fallback) + `CreateFileW` path handling for Unicode ISO paths.
   - Added `SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL)` in `builtin_dd()` on Windows.
   - Changed `progress_print()` polling interval from `3333 ms` to `1000 ms` for responsive progress output.
   - Updated `-version` on `_WIN32` to exit `0` gracefully with `(not installed)` when `mkisofs.exe` is absent (standalone ISO mode).
   - Updated `_WIN32` burn setup to invoke `win32_lock_and_isolate()`, keeping the `\\.\<drive>:` volume lock/dismount handle alive for the full burn while switching `ioctl_handle` to the exclusive CD-ROM PnP interface handle.
   - Suppressed periodic `0x5C READ BUFFER CAPACITY` (`get_buffer_stats`) during Lead-In (`LBA < 672`, i.e., first 42 x 32 KB ECC blocks) to avoid polling during Lead-In calibration.
   - Added `DISCRATCHER_GROWISOFS_MAX_SECTORS=<N>` support strictly gated on `test_write != 0` (`-use-the-force-luke=dummy`), rounding `N` up to a multiple of 16 sectors and capping `progress.final` and `builtin_dd()` ECC block loop bounds cleanly while preserving full ISO `tracksize` for legal DAO `RESERVE TRACK` (>= `380,000` sectors, 2026-12-07) and calling `disarm_media_written()` on truncated completion so `atexit` skips `SYNC CACHE` before tray reload.
2. **`growisofs_mmc.cpp`** (2026-12-06, updated 2026-12-07):
   - Included `<stdint.h>` and updated `ioctl_fd` / `fumount(intptr_t)` to `intptr_t`.
   - Emitted `<device>: performing OPC...` status message before `SEND OPC INFORMATION` (`0x54`) and waited via `wait_for_unit()` if `0x54` returns `0x20407` or `0x20408` (propagating transport/reset/medium errors immediately, 2026-12-07).
   - Reordered `plusminus_pages_setup()` to configure write speed via `SET STREAMING` (`0xB6`) *before* `page05_setup()` (`MODE SELECT(10)` Page `0x05`) and `SEND OPC INFORMATION` (`0x54`), matching MMC-5 / ImgBurn initialization order.
   - Fixed `set_speed_B6h()` and `pull_velocity()` to query `GET PERFORMANCE` (`0xAC`) Overall Write Performance with `cmd[1] = 0x14` (`Tolerance = 10b` instead of reserved `0x04`), always send `SET STREAMING` (`0xB6`) unconditionally when `-speed` is specified (even when Page `0x2A` already reports the target speed), and copy the exact 4-byte `End LBA` from the matched Write Speed Descriptor (`wsdp + closesti + 4`, falling back to `get_2k_capacity() - 1` only if zero).
   - Fixed DAO `WRITE(10)` timeout decay (`dao_toggle` dropping `180 s -> 60 s` after lead-in `0x20408`): `poor_mans_pwrite64()` now keeps a fixed `600 s` `WRITE(10)` timeout whenever `is_dao` is active (`180 s` non-DAO, with optional `DISCRATCHER_GROWISOFS_TIMEOUT_S=legacy|<seconds>` single-variable override) and tracks lead-in buffer drain separately in `leadin_drain`.
   - Replaced the `0x20408` (`LONG WRITE IN PROGRESS`) polling storm in `poor_mans_pwrite64()` (dropping redundant `0x00 TEST UNIT READY`, `0x5C`, and `0x4A`) with ImgBurn-aligned direct `WRITE(10)` retry pacing (`0/5/10/20 ms` in Lead-In `LBA < 672` and `0/1/5 ms` in Data Zone `LBA >= 672`, bounded by a `600,000 ms` elapsed-time cap instead of retry count), preventing host wakeups from exceeding post-Lead-In drive buffer drain, and logging total `0x20408` wait duration (`BUSY_0x20408`) while throttling redundant `[QPC]` busy lines.
   - Added `QueryPerformanceCounter` millisecond + `qpcL/utc100ns/qpcR` bracket diagnostics on `_WIN32` (`[QPC +<ms>ms] WRITE(10) ...`, preserving `GetLastError()`/`_errno()`, sampling post-`fflush` `qpc_t0`, reporting `scsi=NA` on transport errors, and logging `xfer`/`residue`) whenever a `WRITE(10)` takes `>= 500 ms`, returns non-zero status, or falls in opt-in `DISCRATCHER_GROWISOFS_TRACE` windows, plus `[SETUP]` hex traces for `0xB6`, `0x55`, `0x54`, and `0x53`.
   - Kept full ISO `blocks` in `minus_r_reserve_track()` even when `DISCRATCHER_GROWISOFS_MAX_SECTORS=<N>` truncates `Test Write` (2026-12-07), added `disarm_media_written()`, optional `DISCRATCHER_GROWISOFS_FORCE_OPC=1` in `test_write`, and post-`Test Write` tray reload (`Eject -> Load`) in `media_reload()` on `_WIN32` when `notray` is not set.
   - Cleared `media_written = 0` on **all** fatal `WRITE` failures (2026-12-07, including `03/0C/00` Medium Error as well as Win32 transport timeouts, short `WRITE` transfers, and `SK=06` `UNIT ATTENTION`) so `atexit` never issues `FLUSH CACHE` (`0x35`) after a failed `WRITE(10)`, and propagated `flush_cache()` / `wait_for_unit()` failures to exit non-zero in all `*_finalize()` handlers.
   - Added `win32_lock_and_isolate()` (with opt-in `DISCRATCHER_GROWISOFS_NO_ISOLATE=1` single-variable A/B bypass) and `win32_finalize_release_locks()` across all `*_finalize()` / `ram_reload()` `_exit()` paths to guarantee deterministic lock teardown.
   - Tracked `door_locked` / `transport_aborted` state so `ensure_door_unlocked()` (`0x1E prevent=0`) and `win32_finalize_release_locks()` always run on every `*_finalize()` / `ram_reload()` / setup-`atexit` path unless a transport/UA abort occurred (fixing locked trays after `03/0C/00` fatal `WRITE` errors).
   - Aligned DVD-R DAO setup with ImgBurn / NativeScsi: issued best-effort initial `0x35 SYNCHRONIZE CACHE` after `0x1E prevent=1`, omitted `0x4A GET EVENT STATUS NOTIFICATION` between `0x54 SEND OPC` and `0x53 RESERVE TRACK`, called `wait_for_unit()` in `minus_r_reserve_track()` only when `0x53` returns `0x20407`/`0x20408` (omitting redundant post-reserve `TUR` when `0x53` succeeds synchronously), added an initial `0x5C READ BUFFER CAPACITY` probe, and retried `0x54` once after `0x53` when pre-reserve OPC returned in `< 1000 ms`.
3. **`transport.hxx`** (2026-12-06, updated 2026-12-07):
   - Included `<stdint.h>` on `_WIN32`, expanded `SPKG.sense` from 18 to 32 bytes, and passed `sizeof(p)` as both input and output buffer lengths in `IOCTL_SCSI_PASS_THROUGH_DIRECT`.
   - Mapped raw `ScsiStatus == 0x08` (BUSY) without sense bytes to `0x20408` (`ERROR_NOT_READY`) and other non-zero SCSI statuses without sense bytes to `-1`; decoded both fixed (`0x70`/`0x71`) and descriptor (`0x72`/`0x73`) sense formats and rejected short `DATA_OUT` transfers on `WRITE` CDBs (`0x2A`/`0xAA`/`0x2E`).
   - Updated `wait_for_unit()` (2026-12-07) to abort immediately and return non-zero on Win32 transport failure (`!cmd.last_io_ok()`, e.g. `ERROR_SEM_TIMEOUT` `121`), `SK=06` (`UNIT ATTENTION` bus reset), or `SK=03` (`MEDIUM ERROR`, e.g. deferred `71 00 03 0C 00` during Lead-Out / OPC).
   - Updated `umount(intptr_t)` to retry `FSCTL_LOCK_VOLUME` (3x) and tolerate `ERROR_INVALID_FUNCTION` / `ERROR_NOT_READY` on `FSCTL_DISMOUNT_VOLUME` for unformatted blank media.
   - Added `current_timeout()`, `last_io_ok()`, `last_sense_valid()`, `last_short_write()`, `last_scsi_status()`, `last_win32_error()`, `last_requested()`, `last_transferred()`, `cdb_bytes()`, `cdb_len()`, `sense_bytes()`, `sense_len()`, `residue()`, `win32_trace_mode()`, `win32_log_setup_cmd()`, and monotonic `QueryPerformanceCounter`/`utc100ns` bracket helpers on `_WIN32` (and enabled `[SETUP]` logging unconditionally on `_WIN32`).
   - Updated `page05_setup()` to perform a best-effort Default Write Page (`MODE SENSE(10)` `PC=10b` `0x85` -> `MODE SELECT(10)`) reset before applying DAO/Incremental Mode Page `0x05`, and to emit `[SETUP]` hex traces when `DISCRATCHER_GROWISOFS_TRACE` is enabled.
   - Implemented Win32 3-handle coexistence isolation (`FSCTL_LOCK_VOLUME` + `FSCTL_DISMOUNT_VOLUME` on `\\.\<drive>:`, `IOCTL_STORAGE_MCN_CONTROL` on a `FILE_READ_ATTRIBUTES` PnP interface handle, and `IOCTL_CDROM_EXCLUSIVE_ACCESS` on a `GENERIC_READ|GENERIC_WRITE` PnP interface handle resolved via `CM_Get_Device_Interface_ListW`), emitting `[LOCK] ...` diagnostics (`iface_found`/`iface_open` + `qpcL/utc100ns/qpcR`) and releasing locks in `FSCTL_UNLOCK_VOLUME + close volume -> exclusive UNLOCK + close iface -> restore/close MCN` order.
4. **`growisofs.manifest` & `growisofs.rc`** (2026-12-06):
   - Added UTF-8 process active code page application manifest for `growisofs.exe` on Windows.
