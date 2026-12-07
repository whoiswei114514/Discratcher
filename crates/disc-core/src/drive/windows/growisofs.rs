//! External `growisofs.exe` subprocess burner backend for Windows DVD/BD media.

use super::super::{burner, mmc, BurnDebugOptions, DvdrWriteMode};
use super::dao::verify_written_spots;
use super::locking::reload_tray_after_test_write;
use super::sptd::{
    open_rw, AlignedBuffer, GenerateConsoleCtrlEvent, ScsiTransport, CREATE_NEW_PROCESS_GROUP,
    CREATE_NO_WINDOW, CTRL_BREAK_EVENT, TEST_UNIT_READY,
};
use super::trace::{env_cdb_trace_enabled, open_burn_log_with_fallback, CdbTraceGuard};
use super::{
    drive_letter, effective_opc_and_verify, effective_reserve_sectors, effective_write_sectors,
    map_wait_err, should_reload_tray_after_test_write, BurnRequest, DaoBurnError,
};
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub(super) fn is_growisofs_transport_abort(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("win32=121")
        || lower.contains("win32=55")
        || lower.contains("win32=1167")
        || lower.contains("error 121")
        || lower.contains("os error 121")
        || lower.contains("semaphore timeout")
        || stderr.contains("信号灯超时")
        || stderr.contains("设备没有连接")
        || lower.contains("device is not connected")
        || lower.contains("sk=6h")
}

/// Returns `true` when `growisofs` failed/cancelled during a real burn and the caller should issue a
/// defense-in-depth `0x1E PREVENT ALLOW MEDIUM REMOVAL (prevent=0)` unlock, skipping `TransportAbort`
/// and `test_write` (which is already handled by `reload_tray_after_test_write`).
pub(super) fn should_unlock_tray_after_growisofs<T>(
    test_write: bool,
    res: &Result<T, DaoBurnError>,
) -> bool {
    !test_write && res.is_err() && !matches!(res, Err(DaoBurnError::TransportAbort(_)))
}

pub(super) fn find_growisofs_exe() -> Option<PathBuf> {
    if let Some(env_path) = std::env::var_os("DISCRATCHER_GROWISOFS") {
        let p = PathBuf::from(env_path);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for name in ["growisofs.exe", "growisofs-x86_64-pc-windows-msvc.exe"] {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("growisofs.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

pub(super) fn is_growisofs_profile(profile: u16) -> bool {
    matches!(
        profile,
        0x0011
            | 0x0012
            | 0x0013
            | 0x0014
            | 0x0015
            | 0x0016
            | 0x001A
            | 0x001B
            | 0x002A
            | 0x002B
            | 0x0041
            | 0x0042
            | 0x0043
    )
}


pub(super) fn build_growisofs_args_with_debug(
    letter: &str,
    iso: &str,
    speed: u8,
    perform_opc: bool,
    is_blank_dvdr: bool,
    write_mode: DvdrWriteMode,
    debug: &BurnDebugOptions,
) -> Vec<String> {
    let (_, effective_opc) = effective_opc_and_verify(false, perform_opc, debug);
    let mut args = vec![
        "-dvd-compat".to_string(),
        "-use-the-force-luke=tty".to_string(),
        "-use-the-force-luke=notray".to_string(),
        "-use-the-force-luke=bufsize:32m".to_string(),
    ];
    if debug.test_write {
        args.push("-use-the-force-luke=dummy".to_string());
    }
    if is_blank_dvdr && write_mode == DvdrWriteMode::Dao {
        args.push("-use-the-force-luke=dao".to_string());
    }
    if !effective_opc {
        args.push("-use-the-force-luke=noopc".to_string());
    }
    if speed > 0 {
        args.push(format!("-speed={speed}"));
    }
    args.push("-Z".to_string());
    args.push(format!("{letter}={iso}"));
    args
}

pub(super) fn burn_with_growisofs(
    exe: &std::path::Path,
    req: &BurnRequest<'_>,
    tray_reloaded: &mut bool,
) -> Result<(), DaoBurnError> {
    let drive_id = req.drive_id;
    let iso = req.iso;
    let speed = req.speed;
    let verify = req.verify;
    let perform_opc = req.perform_opc;
    let write_mode = req.write_mode;
    let debug = req.debug;
    let cancel = req.cancel;
    let on_progress = req.on_progress;
    let mut log = open_burn_log_with_fallback("last-burn-growisofs.log", Some(iso));
    let mut write_log = |msg: &str| {
        if let Some(ref mut w) = log {
            let _ = writeln!(w, "{msg}");
            let _ = w.flush();
        }
    };
    let _cdb_trace = CdbTraceGuard::enter(debug.full_cdb_trace || env_cdb_trace_enabled(), Some(iso));

    let outcome: Result<(), DaoBurnError> = (|| {
        let file = File::open(iso).map_err(|e| DaoBurnError::Failed(format!("无法打开镜像：{e}")))?;
        let file_len = file
            .metadata()
            .map_err(|e| DaoBurnError::Failed(format!("读取镜像信息失败：{e}")))?
            .len();
        drop(file);
        if file_len == 0 {
            return Err(DaoBurnError::Failed("镜像文件为空".into()));
        }
        let file_sectors = u32::try_from(file_len.div_ceil(2048))
            .map_err(|_| DaoBurnError::Failed("镜像大小超出 32 位扇区范围".into()))?;
        let (effective_verify, effective_opc) = effective_opc_and_verify(verify, perform_opc, debug);
        let reserve_sectors = effective_reserve_sectors(file_sectors, debug);
        let write_sectors = effective_write_sectors(file_sectors, debug);

        let (prof, disc_status, supports_test_write) = {
            let mut probe = open_rw(drive_id).map_err(DaoBurnError::Failed)?;
            for _ in 0..3 {
                if probe.exec(&TEST_UNIT_READY, None).is_ok() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            let prof = probe.current_profile();
            let st = probe.disc_status();
            let test_cap = if debug.test_write {
                let mut mp_2a = AlignedBuffer::new_zeroed(0xFC);
                probe
                    .exec(&mmc::mode_sense_10(0x2A, mp_2a.as_slice().len() as u16), Some(mp_2a.as_mut_slice()))
                    .is_ok()
                    && mmc::mode_page_2a_supports_test_write(mp_2a.as_slice())
            } else {
                false
            };
            (prof, st, test_cap)
        };
        write_log(&format!(
            "PROBE drive={drive_id} profile={prof:?} disc_status={disc_status:?} test_write={} test_cap={supports_test_write} effective_opc={effective_opc} reserve_sectors={reserve_sectors} write_sectors={write_sectors}",
            debug.test_write
        ));
        if debug.test_write {
            if prof != Some(mmc::PROFILE_DVDR_SEQ) || disc_status != Some(0) {
                return Err(DaoBurnError::Failed(
                    "growisofs Test Write 模拟刻录仅支持空白单层 DVD-R 光盘，已安全中止".into(),
                ));
            }
            if !supports_test_write {
                return Err(DaoBurnError::Failed(
                    "当前光驱未声明支持 Test Write 模拟刻录（Mode Page 0x2A TestWrite=0），已安全中止".into(),
                ));
            }
        } else if !prof.is_some_and(is_growisofs_profile) {
            return Err(DaoBurnError::Unsupported);
        }

        let letter = drive_letter(drive_id)
            .ok_or_else(|| DaoBurnError::Failed(format!("{drive_id} 没有盘符，无法交给 growisofs")))?;
        let is_blank_dvdr = prof == Some(mmc::PROFILE_DVDR_SEQ) && disc_status == Some(0);
        let args = build_growisofs_args_with_debug(&letter, iso, speed, perform_opc, is_blank_dvdr, write_mode, debug);
        write_log(&format!("SPAWN {} {}", exe.display(), args.join(" ")));
        on_progress(0.0, &format!("初始化刻录引擎 (growisofs, {})…", write_mode.label()));

        let mut cmd = Command::new(exe);
        cmd.args(&args)
            .creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if debug.full_cdb_trace && std::env::var_os("DISCRATCHER_GROWISOFS_TRACE").is_none() {
            cmd.env("DISCRATCHER_GROWISOFS_TRACE", "1");
        }
        if debug.test_write && debug.force_opc_in_test_write {
            cmd.env("DISCRATCHER_GROWISOFS_FORCE_OPC", "1");
        }
        if debug.test_write && debug.max_sectors.is_some() {
            cmd.env("DISCRATCHER_GROWISOFS_MAX_SECTORS", write_sectors.to_string());
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| DaoBurnError::Failed(format!("无法启动 {}：{e}", exe.display())))?;

        let (tx, rx) = mpsc::channel::<(bool, String)>();
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");

        let tx_out = tx.clone();
        let out_thread = std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx_out.send((false, line)).is_err() {
                    break;
                }
            }
        });
        let err_thread = std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if tx.send((true, line)).is_err() {
                    break;
                }
            }
        });

        let mut stderr_lines: Vec<String> = Vec::new();
        let mut last_pct = 0.0f64;
        let mut stopped_at: Option<Instant> = None;

        loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok((is_err, line)) => {
                    write_log(&format!("[{}] {line}", if is_err { "stderr" } else { "stdout" }));
                    if is_err && !line.trim().is_empty() {
                        stderr_lines.push(line.clone());
                    }
                    if let Some(p) = burner::parse_growisofs_line(&line) {
                        if let Some(pct) = p.percent {
                            last_pct = last_pct.max(pct);
                        }
                        on_progress(last_pct, &p.message);
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }

            if cancel.load(Ordering::Relaxed) {
                match stopped_at {
                    None => {
                        let sent = unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, child.id()) != 0 };
                        write_log(&format!("CANCEL requested -> CTRL_BREAK_EVENT sent={sent}"));
                        if !sent {
                            let _ = child.kill();
                        }
                        stopped_at = Some(Instant::now());
                    }
                    Some(t) if t.elapsed() >= Duration::from_secs(10) => {
                        write_log("CANCEL grace expired -> kill()");
                        let _ = child.kill();
                        break;
                    }
                    Some(_) => {}
                }
            }
        }

        let status = child.wait().map_err(|e| DaoBurnError::Failed(format!("等待 growisofs 退出失败：{e}")))?;
        let _ = out_thread.join();
        let _ = err_thread.join();
        write_log(&format!("EXIT code={:?}", status.code()));

        if stopped_at.is_some() {
            return Err(DaoBurnError::Cancelled);
        }

        if !status.success() {
            let code = status.code().unwrap_or(-1);
            let stderr_all = stderr_lines.join("\n");
            let msg = burner::format_growisofs_error(&stderr_all, code);
            if is_growisofs_transport_abort(&stderr_all) {
                return Err(DaoBurnError::TransportAbort(msg));
            }
            return Err(DaoBurnError::Failed(msg));
        }

        if debug.test_write {
            return Ok(());
        }

        if effective_verify {
            on_progress(99.5, "校验刻录结果");
            let mut vd = open_rw(drive_id).map_err(DaoBurnError::Failed)?;
            let _ = vd.wait_ready(cancel, true, Duration::from_secs(15));
            verify_written_spots(&mut vd, iso, file_len, file_sectors, cancel).map_err(map_wait_err)?;
        }

        on_progress(100.0, "刻录完成");
        Ok(())
    })();

    if should_reload_tray_after_test_write(debug.test_write, &outcome) {
        *tray_reloaded = true;
        let (reloaded, disc_st) = reload_tray_after_test_write(drive_id, &mut write_log, on_progress);
        match &outcome {
            Ok(()) => {
                write_log(&format!("DONE test_write ok reloaded={reloaded} disc_status={disc_st:?}"));
                if reloaded {
                    on_progress(100.0, "模拟刻录完成（激光未写盘，光盘仍为空白）");
                } else {
                    on_progress(100.0, "模拟刻录完成（请手动弹出并合上光驱托盘以刷新空白盘状态）");
                }
            }
            Err(err) => {
                write_log(&format!(
                    "TEST_WRITE cleanup reload after err={err:?}: reloaded={reloaded} disc_status={disc_st:?}"
                ));
            }
        }
    } else if debug.test_write {
        write_log("WARN TEST_WRITE skipping tray reload due to TransportAbort");
    }

    if should_unlock_tray_after_growisofs(debug.test_write, &outcome) {
        if let Ok(mut ud) = open_rw(drive_id) {
            let r = ud.exec_once(&mmc::prevent_medium_removal(false), None, 5);
            write_log(&format!(
                "UNLOCK_TRAY fallback (0x1E 00): {}",
                match r {
                    Ok(()) => "ok".to_string(),
                    Err(f) => f.text(0x1E),
                }
            ));
        }
    }

    outcome
}
