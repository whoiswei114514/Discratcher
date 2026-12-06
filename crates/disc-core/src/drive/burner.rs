//! Hand an image to the platform's burning tool and stream its progress.

use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(100);
/// How long the tool gets to shut down before it is killed outright.
const TERMINATE_GRACE: Duration = Duration::from_secs(10);

/// Which part of the burn a progress report belongs to. A rewritable disc that has been
/// written is erased first, by a tool of its own, and its progress must never pass for the
/// write's: the page reveals the picture on the disc as the write goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BurnPhase {
    Erase,
    #[default]
    Write,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BurnProgress {
    pub phase: BurnPhase,
    pub percent: Option<f64>,
    pub message: String,
}

/// Parse one `hdiutil -puppetstrings` line.
pub fn parse_hdiutil_line(line: &str) -> Option<BurnProgress> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    // The man page says PERCENTAGE, hdiutil has been seen printing PERCENT: take either.
    if let Some(v) = line.strip_prefix("PERCENTAGE:").or_else(|| line.strip_prefix("PERCENT:")) {
        let p: f64 = v.trim().parse().ok()?;
        return Some(BurnProgress { percent: (p >= 0.0).then_some(p), ..Default::default() });
    }
    let msg = line.strip_prefix("MESSAGE:").unwrap_or(line).trim();
    Some(BurnProgress { message: msg.to_string(), ..Default::default() })
}

/// Parse one stdout or stderr line emitted by `growisofs`.
pub fn parse_growisofs_line(line: &str) -> Option<BurnProgress> {
    let trimmed = line.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("[QPC ")
        || trimmed.starts_with("[LOCK]")
        || trimmed.starts_with("[SETUP]")
        || trimmed.starts_with("[SETUP ")
    {
        return None;
    }
    if let (Some(open), Some(close_rel)) = (trimmed.find('('), trimmed.find("%)")) {
        if open < close_rel {
            if let Ok(pct) = trimmed[open + 1..close_rel].trim().parse::<f64>() {
                let tail = trimmed[close_rel + 2..].trim();
                let speed = tail
                    .split('@')
                    .nth(1)
                    .and_then(|s| s.split([',', ' ']).next())
                    .map(str::trim)
                    .unwrap_or("");
                let ubu = tail
                    .split("UBU")
                    .nth(1)
                    .and_then(|s| s.trim().strip_suffix('%').or_else(|| s.trim().split('%').next()))
                    .and_then(|s| s.trim().parse::<f64>().ok());
                let scaled = (pct * 0.99).clamp(0.0, 99.0);
                let message = if speed.eq_ignore_ascii_case("0x") || (pct <= 0.0 && speed.is_empty()) {
                    if pct > 0.0 {
                        "写入数据 · 等待光驱缓存…".to_string()
                    } else {
                        "写入 Lead-In / 启动刻录…".to_string()
                    }
                } else if !speed.is_empty() {
                    if let Some(u) = ubu.filter(|v| *v > 0.0 && *v <= 100.0) {
                        format!("写入数据 · {speed} (缓存 {u:.0}%)")
                    } else {
                        format!("写入数据 · {speed}")
                    }
                } else {
                    "写入数据".to_string()
                };
                return Some(BurnProgress { phase: BurnPhase::Write, percent: Some(scaled), message });
            }
        }
    }
    if trimmed.starts_with("builtin_dd:") && trimmed.contains("out @ average") {
        return Some(BurnProgress {
            phase: BurnPhase::Write,
            percent: Some(99.0),
            message: "数据写入完成，准备封盘…".into(),
        });
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("performing opc") {
        return Some(BurnProgress { phase: BurnPhase::Write, percent: None, message: "校准激光功率 (OPC)…".into() });
    }
    if lower.contains("engaging") && lower.contains("dao") {
        return Some(BurnProgress { phase: BurnPhase::Write, percent: None, message: "初始化光驱 (DAO)…".into() });
    }
    if trimmed.contains("Current Write Speed") {
        if let Some((_, rest)) = trimmed.split_once("is ") {
            let speed_text = rest.trim().trim_end_matches('.');
            return Some(BurnProgress {
                phase: BurnPhase::Write,
                percent: None,
                message: format!("写入速度 {speed_text}"),
            });
        }
    }
    if lower.contains("reserving") && lower.contains("blocks") {
        return Some(BurnProgress { phase: BurnPhase::Write, percent: None, message: "预留轨道…".into() });
    }
    if lower.contains("flushing cache") {
        return Some(BurnProgress { phase: BurnPhase::Write, percent: Some(99.0), message: "封盘 · 刷新缓存…".into() });
    }
    if lower.contains("updating rma")
        || lower.contains("closing track")
        || lower.contains("closing disc")
        || lower.contains("closing session")
        || lower.contains("writing lead-out")
    {
        return Some(BurnProgress { phase: BurnPhase::Write, percent: Some(99.3), message: "封盘…".into() });
    }
    None
}

/// Format `growisofs` failure output into a concise diagnostic message with Chinese hints.
pub fn format_growisofs_error(stderr: &str, code: i32) -> String {
    let diag_lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with(":-(") || l.starts_with("FATAL:") || l.starts_with("WARNING:"))
        .collect();
    let raw = if !diag_lines.is_empty() {
        diag_lines
            .iter()
            .filter(|l| !l.starts_with("WARNING:"))
            .copied()
            .collect::<Vec<_>>()
            .join(" | ")
    } else {
        stderr
            .lines()
            .rev()
            .map(str::trim)
            .find(|l| {
                !l.is_empty()
                    && !l.starts_with("[QPC ")
                    && !l.starts_with("[LOCK]")
                    && !l.starts_with("[SETUP]")
                    && !l.starts_with("[SETUP ")
            })
            .or_else(|| stderr.lines().rev().map(str::trim).find(|l| !l.is_empty()))
            .unwrap_or("")
            .to_string()
    };
    let lower = stderr.to_ascii_lowercase();
    let hint = if lower.contains("access is denied") || lower.contains("拒绝访问") {
        Some("需要以管理员身份运行才能直接访问光驱")
    } else if lower.contains("sharing violation")
        || lower.contains("being used by another process")
        || lower.contains("unable to umount")
    {
        Some("光驱正被其他程序占用，请关闭资源管理器窗口或其他刻录软件")
    } else if lower.contains("sk=3h/asc=73h") || lower.contains("asc=73h") || lower.contains("power calibration") {
        Some("激光功率校准区 (PCA) 写入失败，请更换新的空白光盘")
    } else if lower.contains("sk=3h/asc=0ch") || lower.contains("asc=0ch") || lower.contains("write error") {
        Some("光盘介质写入错误（常见于 WOPC 校准失败、盘片不兼容或供电/倍速过高）")
    } else if lower.contains("sk=5h/asc=21h") || lower.contains("asc=21h") || lower.contains("invalid address") {
        Some("写入地址无效，光驱可能已中止当前轨道")
    } else if lower.contains("blocks are free") {
        Some("ISO 镜像超出了光盘可用容量")
    } else if lower.contains("sk=2h/asc=3ah") || lower.contains("asc=3ah") || lower.contains("medium not present") {
        Some("光驱中没有光盘")
    } else if lower.contains("media is not recognized as recordable dvd") {
        Some("光驱中的光盘不是可刻录的 DVD 介质")
    } else {
        None
    };
    let detail = if raw.is_empty() { format!("growisofs 退出码 {code}") } else { raw };
    match hint {
        Some(h) => format!("{h}（{detail}；exit={code}）"),
        None => format!("{detail}（exit={code}）"),
    }
}

/// The speed to ask for, in sectors per second: the fastest the drive lists for this disc
/// at or below `wanted`, or its slowest when it lists none that low.
///
/// One "x" is not the same number everywhere: 4x is 2770 sectors per second by the book
/// (692.5 each) and 2705 on an ASUS DRW-24D1ST (676.25 each). Sent as it is, 2770 is a
/// speed the drive does not have, and what it does then is up to its firmware: some take
/// the next one up, which writes faster than was chosen. A listed value is honoured as it
/// is. The 2% allows a drive that rounds its own 4x a little above the book's.
pub fn pick_speed(wanted: i64, listed: &[i64]) -> i64 {
    let ceiling = wanted + wanted / 50;
    let positive = || listed.iter().copied().filter(|&s| s > 0);
    positive().filter(|&s| s <= ceiling).max().or_else(|| positive().min()).unwrap_or(wanted)
}

/// IMAPI_FORMAT2_DATA_WRITE_ACTION_FINALIZATION: entered once IMAPI starts
/// closing the disc (and also emitted during abort/timeout cleanup).
pub const ACTION_FINALIZING: i64 = 5;

/// Minimum share of sectors that must have been reported written before an
/// error during finalization counts as a completed burn. Covers the gap
/// between the last half-second progress callback and finalization while
/// rejecting early write timeouts that still emit ACTION_FINALIZING on abort.
const FINALIZE_MIN_PERCENT: i64 = 95;

/// Whether a burn that then reported an error had already put all its data on the disc.
/// Some drives fail the closing step (issue #9: "feature page not current") after a
/// complete write; that disc reads and measures fine, so the burn counts as done.
pub fn wrote_everything(furthest_action: i64, last_lba: i64, sectors: i64) -> bool {
    if sectors <= 0 || last_lba < 0 {
        return false;
    }
    if last_lba + 1 >= sectors {
        return true;
    }
    furthest_action >= ACTION_FINALIZING
        && last_lba.saturating_mul(100) >= sectors.saturating_mul(FINALIZE_MIN_PERCENT)
}

/// Command line for the platforms that burn with an external tool. Windows burns in process
/// through IMAPI2 instead, so this is only reached from macOS and Linux.
pub fn burn_command(drive_id: &str, iso: &str, speed: u8, verify: bool) -> Result<Vec<String>, String> {
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (drive_id, iso, speed, verify);
        return Err("这个平台没有刻录后端".into());
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let _ = drive_id;
    #[cfg(target_os = "macos")]
    {
        let mut a = vec!["hdiutil".to_string(), "burn".into(), iso.into(), "-puppetstrings".into(), "-speed".into(), speed.to_string()];
        if !verify {
            a.push("-noverifyburn".into());
        }
        return Ok(a);
    }
    #[cfg(target_os = "linux")]
    {
        let mut a = vec!["growisofs".to_string(), "-dvd-compat".into(), format!("-speed={speed}")];
        // growisofs overwrites a DVD+RW by itself; nothing here erases anything yet.
        let _ = verify;
        a.push("-Z".into());
        a.push(format!("{drive_id}={iso}"));
        return Ok(a);
    }
    #[allow(unreachable_code)]
    Err("这个平台没有刻录后端".into())
}

/// Command line for the quick erase a written rewritable disc needs before it can be
/// burned again, where the erase is a tool of its own: macOS. Windows erases through
/// IMAPI2 in `drive::erase`. diskutil leaves the disc in the drive, where drutil's erase
/// ejects it.
pub fn erase_command(drive_id: &str) -> Result<Vec<String>, String> {
    if cfg!(target_os = "macos") {
        Ok(["diskutil", "eraseOptical", "quick", drive_id].map(String::from).to_vec())
    } else {
        Err("这个平台不能擦除光盘".into())
    }
}

/// Asks the tool to stop, so it can release the drive itself.
fn terminate(child: &mut Child) {
    #[cfg(unix)]
    let _ = Command::new("kill").args(["-TERM", &child.id().to_string()]).status();
    #[cfg(not(unix))]
    let _ = child.kill();
}

/// Burns, reporting hdiutil's puppet strings as the write's progress. Blocks until the tool
/// exits. Setting `cancel` stops the burn and returns `已取消`; a disc stopped mid-write is
/// lost.
pub fn burn(argv: &[String], cancel: &AtomicBool, on_progress: &mut dyn FnMut(BurnProgress)) -> Result<(), String> {
    let log = burn_log::mark();
    let is_growisofs = argv
        .first()
        .is_some_and(|cmd| cmd.rsplit(['/', '\\']).next().is_some_and(|b| b.starts_with("growisofs")));
    run(argv, cancel, &mut |line| {
        let parsed = if is_growisofs { parse_growisofs_line(line) } else { parse_hdiutil_line(line) };
        if let Some(p) = parsed {
            on_progress(p);
        }
    })
    .map_err(|e| if e == "已取消" { e } else { burn_log::reason_since(log).map_or_else(|| said("刻录失败", e), |why| format!("刻录失败：{why}")) })
}

/// macOS writes the drive's own answer to a failed burn only to its DiscRecording log;
/// hdiutil itself prints a generic error, sometimes one that has nothing to do with it
/// ("Not a directory" for a drive that could not calibrate its laser on the disc).
mod burn_log {
    #[cfg(target_os = "macos")]
    fn path() -> Option<std::path::PathBuf> {
        std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join("Library/Logs/DiscRecording.log"))
    }

    /// Where the log ends before a burn, so only that burn's lines are read after it.
    pub fn mark() -> Option<u64> {
        #[cfg(target_os = "macos")]
        return Some(path().and_then(|p| std::fs::metadata(p).ok()).map_or(0, |m| m.len()));
        #[cfg(not(target_os = "macos"))]
        None
    }

    pub fn reason_since(mark: Option<u64>) -> Option<String> {
        #[cfg(target_os = "macos")]
        {
            use std::io::{Read, Seek, SeekFrom};
            let mut f = std::fs::File::open(path()?).ok()?;
            f.seek(SeekFrom::Start(mark?)).ok()?;
            let mut bytes = Vec::new();
            f.read_to_end(&mut bytes).ok()?;
            return super::logged_failure(&String::from_utf8_lossy(&bytes));
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = mark;
            None
        }
    }
}

/// The reason a burn failed, from the drive's sense code in a DiscRecording log, in words
/// the page can show. None when the log names no sense code.
pub fn logged_failure(log: &str) -> Option<String> {
    let sense = log.lines().rev().find_map(|l| l.split_once("Burn sense:").map(|(_, s)| s.trim()))?;
    let (code, text) = sense.split_once(' ').unwrap_or((sense, ""));
    let mut parts = code.split('/').map(|p| u8::from_str_radix(p, 16).ok());
    let (key, asc, ascq) = (parts.next()??, parts.next()??, parts.next()??);
    Some(match (key, asc, ascq) {
        (_, 0x73, 0x03) => "光驱无法在这张盘上校准激光功率，盘上没有写入数据。这张盘可能与此光驱不兼容，请换一张盘或换一台光驱再试".into(),
        (_, 0x73, _) => format!("光驱无法在这张盘上完成写入准备（{text}）。请换一张盘或换一台光驱再试"),
        (_, 0x0C, _) => "写入过程中光盘出错，这张盘已无法使用。可降低刻录速度或换一张盘再试".into(),
        (_, 0x30, _) => "光驱不支持这张光盘".into(),
        (_, 0x3A, _) => "光驱中没有光盘".into(),
        (_, 0x21, _) => "镜像超出了光盘的容量".into(),
        (0x04, ..) => format!("光驱硬件出错（{text}）"),
        _ => format!("光驱报告错误 {code}（{text}）"),
    })
}

/// The tool's own words, under a heading that says which step they are about: hdiutil and
/// diskutil answer in English, and the page shows the error as it is.
fn said(what: &str, e: String) -> String {
    if e == "已取消" || e.starts_with(what) { e } else { format!("{what}：{e}") }
}

/// The one report an erase makes, with no percentage: diskutil draws its progress as a bar
/// on a single line, which only arrives once the erase is over, and IMAPI2 is not asked.
pub fn erase_started() -> BurnProgress {
    BurnProgress { phase: BurnPhase::Erase, percent: None, message: "正在擦除光盘…".into() }
}

/// Runs the erase tool. `cancel` only stops waiting for it, and nothing is burned after.
pub fn erase(argv: &[String], cancel: &AtomicBool) -> Result<(), String> {
    run(argv, cancel, &mut |_| {}).map_err(|e| said("擦除失败", e))
}

/// Runs a tool to the end, handing each line it prints to `on_line`. Its own error text
/// goes back unchanged: a refused drive or medium is reported better there than anything
/// guessed here.
fn run(argv: &[String], cancel: &AtomicBool, on_line: &mut dyn FnMut(&str)) -> Result<(), String> {
    let mut child = Command::new(&argv[0])
        .args(&argv[1..])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("无法启动 {}：{e}", argv[0]))?;
    let stderr = child.stderr.take().unwrap();
    let err_thread = std::thread::spawn(move || {
        BufReader::new(stderr).lines().map_while(Result::ok).collect::<Vec<_>>().join("\n")
    });
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut last = String::new();
    let mut stopped_at: Option<Instant> = None;
    loop {
        match rx.recv_timeout(POLL) {
            Ok(line) => {
                if !line.trim().is_empty() {
                    last = line.trim().strip_prefix("MESSAGE:").unwrap_or(line.trim()).to_string();
                }
                on_line(&line);
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if cancel.load(Ordering::Relaxed) {
            match stopped_at {
                None => {
                    terminate(&mut child);
                    stopped_at = Some(Instant::now());
                }
                Some(t) if t.elapsed() > TERMINATE_GRACE => {
                    let _ = child.kill();
                    break;
                }
                Some(_) => {}
            }
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if stopped_at.is_some() {
        return Err("已取消".into());
    }
    let err = err_thread.join().unwrap_or_default();
    if status.success() {
        Ok(())
    } else {
        Err(if err.trim().is_empty() {
        format!("刻录失败：{last}（退出码 {}）", status.code().unwrap_or(-1))
    } else {
        err
    })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_burn_is_explained_by_the_drive_sense_in_the_log() {
        // Thu Dec 3 2026: an 8 cm DVD-R the GUD1N could not calibrate its laser on.
        let log = "hdiutil: Burn started, Thu Dec  3 14:08:54 2026\n\
            hdiutil: Write (10), block: 0, count: 64 -> 3/73/03 Medium Error, Power calibration area error\n\
            hdiutil: Burn failed, Thu Dec  3 14:10:20 2026\n\
            hdiutil: Burn sense: 3/73/03 Medium Error, Power calibration area error\n\
            hdiutil: Burn error: 0x8002006D \u{FFFD}\n";
        assert!(logged_failure(log).unwrap().contains("校准激光功率"));
        assert!(logged_failure("hdiutil: Burn sense: 3/0C/00 Medium Error, Write error").unwrap().contains("写入过程中"));
        assert_eq!(logged_failure("hdiutil: Burn sense: 5/24/00 Invalid field in CDB").unwrap(), "光驱报告错误 5/24/00（Invalid field in CDB）");
        assert_eq!(logged_failure("hdiutil: Burn finished, Thu Dec  3 12:34:04 2026"), None);
    }

    /// The speed sent is one the drive listed: the fastest not above the one chosen.
    #[test]
    fn the_speed_asked_for_is_one_the_drive_lists() {
        // The ASUS DRW-24D1ST: 4x, 8x and 16x at 676.25 sectors per second each.
        let asus = [2705, 5410, 10820];
        assert_eq!(pick_speed(2770, &asus), 2705);
        assert_eq!(pick_speed(5540, &asus), 5410);
        assert_eq!(pick_speed(11080, &asus), 10820);
        // Slower than all of them: the slowest, not the request.
        assert_eq!(pick_speed(1385, &asus), 2705);
        // A drive that lists the book values, or rounds a little above them.
        assert_eq!(pick_speed(2770, &[1385, 2770, 5540]), 2770);
        assert_eq!(pick_speed(2770, &[2800, 5540]), 2800);
        // Nothing listed: the request as it is.
        assert_eq!(pick_speed(2770, &[]), 2770);
    }

    #[test]
    fn an_error_after_the_last_sector_is_not_a_failed_burn() {
        // Closing error after data reached the end of the image still counts as done (issue #9).
        assert!(wrote_everything(5, 2_295_000, 2_295_104));
        assert!(wrote_everything(6, 2_295_103, 2_295_104));
        assert!(wrote_everything(4, 2_295_103, 2_295_104));
        // Early write timeout / abort can emit ACTION_FINALIZING (5) with almost nothing written.
        assert!(!wrote_everything(5, 607, 2_295_104));
        assert!(!wrote_everything(6, 100, 2_295_104));
        assert!(!wrote_everything(5, 0, 0));
        assert!(!wrote_everything(5, -1, 2_295_104));
        assert!(!wrote_everything(4, 1_000_000, 2_295_104));
        assert!(!wrote_everything(-1, -1, 0));
        assert!(!wrote_everything(-1, 0, 0));
    }

    #[test]
    fn parses_puppet_strings() {
        assert_eq!(parse_hdiutil_line("PERCENT:42.5").unwrap().percent, Some(42.5));
        assert_eq!(parse_hdiutil_line("PERCENTAGE:7.5").unwrap().percent, Some(7.5));
        assert_eq!(parse_hdiutil_line("PERCENT:-1.000000").unwrap().percent, None);
        assert_eq!(parse_hdiutil_line("MESSAGE:Burning").unwrap().message, "Burning");
        assert!(parse_hdiutil_line("   ").is_none());
    }

    #[test]
    fn the_erase_is_a_tool_of_its_own() {
        if !cfg!(target_os = "macos") {
            assert!(erase_command("disk8").is_err());
            return;
        }
        // The burn itself never erases: the erase runs first and reports as such.
        let burn = burn_command("disk8", "a.iso", 4, true).unwrap();
        assert!(!burn.iter().any(|a| a.contains("erase")), "{burn:?}");
        assert_eq!(erase_command("disk8").unwrap(), ["diskutil", "eraseOptical", "quick", "disk8"]);
        erase(&["true".to_string()], &AtomicBool::new(false)).unwrap();
        let started = erase_started();
        assert_eq!((started.phase, started.percent), (BurnPhase::Erase, None));
        // And the write's progress says it is the write's.
        assert_eq!(parse_hdiutil_line("PERCENT:3").unwrap().phase, BurnPhase::Write);
    }

    #[test]
    fn reports_tool_failure_text() {
        let argv = ["sh", "-c", "echo boom 1>&2; exit 3"].map(String::from);
        assert_eq!(burn(&argv, &AtomicBool::new(false), &mut |_| {}).unwrap_err(), "刻录失败：boom");
    }

    #[test]
    fn cancel_stops_the_tool_promptly() {
        let argv = ["sh", "-c", "echo PERCENT:10; exec sleep 30"].map(String::from);
        let cancel = AtomicBool::new(false);
        let t = Instant::now();
        let mut seen = None;
        let r = burn(&argv, &cancel, &mut |p| {
            seen = p.percent;
            cancel.store(true, Ordering::Relaxed);
        });
        assert_eq!(r.unwrap_err(), "已取消");
        assert_eq!(seen, Some(10.0));
        assert!(t.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn parses_growisofs_progress_and_phase_lines() {
        let p0 = parse_growisofs_line("          0/4700372992 ( 0.0%) @0x, remaining ??:?? RBU 100.0% UBU   0.0%").unwrap();
        assert_eq!(p0.percent, Some(0.0));
        assert!(p0.message.contains("Lead-In"));

        let p1 = parse_growisofs_line("  123456789/4700372992 ( 2.6%) @8.0x, remaining 7:12 RBU 100.0% UBU  98.4%").unwrap();
        assert!((p1.percent.unwrap() - 2.574).abs() < 1e-6);
        assert!(p1.message.contains("8.0x"));
        assert!(p1.message.contains("98%"));

        let opc = parse_growisofs_line(r"\\.\G:: performing OPC...").unwrap();
        assert_eq!(opc.percent, None);
        assert!(opc.message.contains("OPC"));

        let dao = parse_growisofs_line(r"\\.\G:: engaging DVD-R DAO upon user request...").unwrap();
        assert!(dao.message.contains("DAO"));

        let spd = parse_growisofs_line(r#"\\.\G:: "Current Write Speed" is 8.0x1352KBps."#).unwrap();
        assert!(spd.message.contains("8.0x1352KBps"));

        let flush = parse_growisofs_line(r"\\.\G:: flushing cache").unwrap();
        assert_eq!(flush.percent, Some(99.0));
        assert!(flush.message.contains("刷新缓存"));

        let close = parse_growisofs_line(r"\\.\G:: closing disc").unwrap();
        assert_eq!(close.percent, Some(99.3));
        assert!(close.message.contains("封盘"));
    }

    #[test]
    fn parse_growisofs_line_ignores_qpc_slow_write_and_lock_diagnostics() {
        assert!(parse_growisofs_line("[LOCK] vol_lock=1 dismount=1 mcn_off=1 exclusive=1 iface=1").is_none());
        assert!(parse_growisofs_line("  [LOCK] vol_lock=1 dismount=1 mcn_off=0 exclusive=1 iface=1  ").is_none());
        assert!(
            parse_growisofs_line(
                "[QPC +51234ms] WRITE(10) LBA=66784(0x104e0) nbl=16 timeout=600s elapsed=620ms err=0x0 scsi=0x00 win32=0"
            )
            .is_none()
        );
        assert!(
            parse_growisofs_line(
                "[QPC +637120ms] WRITE(10) LBA=66784(0x104e0) nbl=16 timeout=600s elapsed=600001ms err=0x5 scsi=0x00 win32=121"
            )
            .is_none()
        );
        assert!(
            parse_growisofs_line(
                "[SETUP] SET STREAMING (0xB6) 28B: 08 00 00 00 00 00 00 00 00 23 10 1F -> GOOD (2ms)"
            )
            .is_none()
        );
        assert!(
            parse_growisofs_line(
                "[SETUP +14ms] MODE SELECT (0x55) Page 05 60B: 05 32 72 25 08 10 -> GOOD"
            )
            .is_none()
        );
    }

    #[test]
    fn formats_growisofs_errors_with_helpful_hints() {
        let denied = format_growisofs_error(":-( unable to open \\\\.\\G:: Access is denied.", 65541);
        assert!(denied.contains("管理员"));
        assert!(denied.contains("65541"));

        let wopc = format_growisofs_error(":-( unable to WRITE@LBA=10500h: Input/output error\n:-( SK=3h/ASC=0Ch/ACQ=00h", 5);
        assert!(wopc.contains("写入错误"));

        let pca = format_growisofs_error(":-( PERFORM OPC failed: SK=3h/ASC=73h/ACQ=03h", 5);
        assert!(pca.contains("PCA"));

        let space = format_growisofs_error(":-( \\\\.\\G:: 2295104 blocks are free, 2297888 to be written!", 28);
        assert!(space.contains("超出"));
    }
}
