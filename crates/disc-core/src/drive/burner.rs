//! Hand an image to the platform's burning tool and stream its progress.

use super::DiscUse;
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

/// `growisofs -Z` writes from byte zero. Use the byte counts, not the RBU and UBU
/// percentages on the same line, which report buffer use rather than disc progress.
fn growisofs_percent(line: &str) -> Option<f64> {
    let line = line.trim_start();
    if line.starts_with("Executing 'builtin_dd ") {
        return Some(0.0);
    }
    let (counts, _) = line.split_once(" (")?;
    let (written, total) = counts.split_once('/')?;
    let written = written.parse::<u64>().ok()?;
    let total = total.parse::<u64>().ok()?;
    if total == 0 || written > total {
        return None;
    }
    Some(100.0 * written as f64 / total as f64)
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
pub fn burn_command(drive_id: &str, iso: &str, speed: u8, verify: bool, disc: DiscUse) -> Result<Vec<String>, String> {
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (drive_id, iso, speed, verify, disc);
        return Err("这个平台没有刻录后端".into());
    }
    #[cfg(target_os = "macos")]
    {
        let _ = disc;
        let mut a = vec!["hdiutil".to_string(), "burn".into(), iso.into(), "-puppetstrings".into(), "-speed".into(), speed.to_string()];
        // Left to itself hdiutil takes the first drive it finds.
        if let Some(path) = super::macos::burner_path(drive_id)? {
            a.push("-device".into());
            a.push(path);
        }
        if !verify {
            a.push("-noverifyburn".into());
        }
        return Ok(a);
    }
    #[cfg(target_os = "linux")]
    {
        let mut a = vec!["growisofs".to_string(), "-dvd-compat".into(), format!("-speed={speed}")];
        // DVD+RW is erased by writing the new image from sector zero. Without a
        // terminal growisofs refuses an existing ISO filesystem unless the caller
        // confirms the overwrite. Only a freshly checked DVD+RW gets this option.
        if disc == DiscUse::Erasable {
            a.push("-use-the-force-luke=tty".into());
        }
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

/// Streams write progress until the tool exits. Setting `cancel` stops the burn and
/// returns `已取消`; a write-once disc stopped mid-write is lost.
pub fn burn(argv: &[String], cancel: &AtomicBool, on_progress: &mut dyn FnMut(BurnProgress)) -> Result<(), String> {
    let log = burn_log::mark();
    run("刻录失败", argv, cancel, &mut |line| {
        if cfg!(target_os = "linux") {
            let line = line.trim();
            if !line.is_empty() {
                on_progress(BurnProgress { percent: growisofs_percent(line), message: line.to_string(), ..Default::default() });
            }
        } else if let Some(p) = parse_hdiutil_line(line) {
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
/// the page can show. None when the log names no sense code. The explanation is the one
/// every backend shares (`sense_explanation`); a code with no known answer keeps the
/// drive's own words from the log. Either way the code ends the message, in brackets,
/// as it does in `sense_failure`: one place to look for it, and one to copy for a report.
pub fn logged_failure(log: &str) -> Option<String> {
    let sense = log.lines().rev().find_map(|l| l.split_once("Burn sense:").map(|(_, s)| s.trim()))?;
    let (code, text) = sense.split_once(' ').unwrap_or((sense, ""));
    let mut parts = code.split('/').map(|p| u8::from_str_radix(p, 16).ok());
    let (key, asc, ascq) = (parts.next()??, parts.next()??, parts.next()??);
    Some(match super::sense_explanation(key, asc, ascq) {
        Some(why) => format!("{why}（sense {code}）"),
        None => format!("{}（{}）", super::UNKNOWN_SENSE, format!("sense {code} {text}").trim_end()),
    })
}

/// Puts the step an error is about in front of it, unless it already says so.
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
    run("擦除失败", argv, cancel, &mut |_| {}).map_err(|e| said("擦除失败", e))
}

fn spawn_error(tool: &str, e: std::io::Error) -> String {
    if tool == "growisofs" && e.kind() == std::io::ErrorKind::NotFound {
        "找不到 growisofs，请先安装 dvd+rw-tools（例如 sudo apt install dvd+rw-tools）".into()
    } else {
        format!("无法启动系统的刻录工具，请重启电脑后重试（{tool}，{e}）")
    }
}

/// A failed tool as the page shows it. The tools answer in English: the drive's sense code
/// is explained when they print one, and otherwise their last lines stay behind our words.
fn tool_failure(what: &str, output: &str) -> String {
    if let Some((key, asc, ascq)) = growisofs_sense(output) {
        if let Some(why) = super::sense_explanation(key, asc, ascq) {
            return format!("{what}：{why}（sense {key:02X}/{asc:02X}/{ascq:02X}）");
        }
    }
    let lines: Vec<&str> = output.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let tail = lines[lines.len().saturating_sub(3)..].join(" / ");
    format!("{what}：系统的刻录工具报告了错误。请换一张盘再试；仍失败请重新插拔光驱或换一台光驱（{tail}）")
}

/// The sense code growisofs prints for a refused command, as in
/// `:-[ WRITE@LBA=0h failed with SK=3h/ASC=0Ch/ACQ=00h]: Input/output error`. A failed write
/// is the cause and what follows it only the consequence, so it goes first; else the last.
fn growisofs_sense(output: &str) -> Option<(u8, u8, u8)> {
    let field = |line: &str, name: &str| {
        let rest = line.split_once(name)?.1;
        u8::from_str_radix(rest.split_once('h')?.0, 16).ok()
    };
    let parse = |line: &str| Some((field(line, "SK=")?, field(line, "ASC=")?, field(line, "ACQ=")?));
    let write = output.lines().filter(|l| l.contains("WRITE@LBA=")).find_map(parse);
    write.or_else(|| output.lines().rev().find_map(parse))
}

/// Runs a tool to the end, handing each line it prints to `on_line`. `what` opens the
/// message when the tool fails.
fn run(what: &str, argv: &[String], cancel: &AtomicBool, on_line: &mut dyn FnMut(&str)) -> Result<(), String> {
    let mut child = Command::new(&argv[0])
        .args(&argv[1..])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| spawn_error(&argv[0], e))?;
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
        let code = status.code().unwrap_or(-1);
        crate::trace::push_trace(&format!("{} failed: exit={code} {}", argv[0], if err.trim().is_empty() { &last } else { &err }));
        Err(tool_failure(what, &if err.trim().is_empty() { format!("{last}\n退出码 {code}") } else { err }))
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
        let write_error = logged_failure("hdiutil: Burn sense: 3/0C/00 Medium Error, Write error").unwrap();
        assert!(write_error.contains("写入过程中"), "{write_error}");
        // The code ends the message, as in every other backend's failure text.
        assert!(write_error.ends_with("（sense 3/0C/00）"), "{write_error}");
        assert_eq!(
            logged_failure("hdiutil: Burn sense: 1/99/99 Something odd").unwrap(),
            format!("{}（sense 1/99/99 Something odd）", crate::drive::UNKNOWN_SENSE)
        );
        // An illegal-request code is the drive refusing the command, not the disc: the
        // shared explanation says so instead of leaving the code unexplained.
        assert!(logged_failure("hdiutil: Burn sense: 5/24/00 Invalid field in CDB").unwrap().contains("不接受这条命令"));
        assert_eq!(logged_failure("hdiutil: Burn finished, Thu Dec  3 12:34:04 2026"), None);
    }

    #[test]
    fn a_failed_tool_is_explained_and_its_own_words_kept() {
        // The write's sense is the cause, not the flush that fails after it.
        let s = tool_failure(
            "刻录失败",
            ":-[ WRITE@LBA=0h failed with SK=3h/ASC=0Ch/ACQ=00h]: Input/output error\n\
             :-[ SYNCHRONOUS FLUSH CACHE failed with SK=5h/ASC=2Ch/ACQ=00h]: Input/output error\n",
        );
        assert!(s.starts_with("刻录失败：写入过程中光盘出错") && s.ends_with("（sense 03/0C/00）"), "{s}");
        // No sense code: the tool's last words end the message.
        let s = tool_failure("擦除失败", "Started erase\n\nError: -69877: Couldn't open device\n");
        assert!(s.starts_with("擦除失败：系统的刻录工具报告了错误"), "{s}");
        assert!(s.ends_with("（Started erase / Error: -69877: Couldn't open device）"), "{s}");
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
    fn growisofs_reports_the_image_written_not_the_buffer_levels() {
        let start = "Executing 'builtin_dd if=/dev/fd/0 of=/lab/target.iso obs=32k seek=0'";
        let first = "    8552448/16777216 (51.0%) @0.9x, remaining 0:05 RBU   0.0% UBU 100.0%";
        let next = "   12910592/16777216 (77.0%) @0.9x, remaining 0:02 RBU   0.0% UBU 100.0%";
        assert_eq!(growisofs_percent(start), Some(0.0));
        assert_eq!(growisofs_percent(first).map(f64::round), Some(51.0));
        assert_eq!(growisofs_percent(next).map(f64::round), Some(77.0));
        assert_eq!(growisofs_percent("  146886656/4700372992 ( 3.1%) @4.0x"), Some(3.125));
        assert_eq!(growisofs_percent("4700372992/4700372992 (100.0%) @4.0x"), Some(100.0));
    }

    #[test]
    fn growisofs_diagnostics_and_invalid_counts_are_not_write_progress() {
        for line in ["RBU 100.0% UBU 99.4%", "builtin_dd: 8192*2KB out @ average 1.0x1352KBps", "0/0 (0.0%)", "2/1 (200.0%)"] {
            assert_eq!(growisofs_percent(line), None);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn only_the_rewrite_confirms_replacing_an_existing_iso() {
        let command = |disc| burn_command("/dev/sr1", "/tmp/disc image.iso", 4, false, disc).unwrap();
        let blank = command(DiscUse::Blank);
        assert_eq!(blank, ["growisofs", "-dvd-compat", "-speed=4", "-Z", "/dev/sr1=/tmp/disc image.iso"]);
        let mut rewrite = command(DiscUse::Erasable);
        assert_eq!(rewrite.remove(3), "-use-the-force-luke=tty");
        assert_eq!(rewrite, blank);
    }

    #[test]
    fn the_erase_is_a_tool_of_its_own() {
        if !cfg!(target_os = "macos") {
            assert!(erase_command("disk8").is_err());
            return;
        }
        // The burn itself never erases: the erase runs first and reports as such.
        let burn = burn_command("disk8", "a.iso", 4, true, DiscUse::Erasable).unwrap();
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
        let said = burn(&argv, &AtomicBool::new(false), &mut |_| {}).unwrap_err();
        assert!(said.starts_with("刻录失败：系统的刻录工具报告了错误") && said.ends_with("（boom）"), "{said}");
        // An erase names itself, even when the tool only printed to stdout.
        let argv = ["sh", "-c", "echo boom; exit 3"].map(String::from);
        let said = erase(&argv, &AtomicBool::new(false)).unwrap_err();
        assert!(said.starts_with("擦除失败：") && said.ends_with("（boom / 退出码 3）"), "{said}");
    }

    #[test]
    fn cancel_stops_the_tool_promptly() {
        let script = if cfg!(target_os = "linux") {
            "echo '   1048576/10485760 (10.0%) @4.0x, remaining 0:02 RBU 100.0% UBU 99.4%'; exec sleep 30"
        } else {
            "echo PERCENT:10; exec sleep 30"
        };
        let argv = ["sh", "-c", script].map(String::from);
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
    fn missing_growisofs_names_the_package_to_install() {
        let e = std::io::Error::new(std::io::ErrorKind::NotFound, "missing");
        assert!(spawn_error("growisofs", e).contains("dvd+rw-tools"));
        let e2 = std::io::Error::new(std::io::ErrorKind::NotFound, "missing");
        let said = spawn_error("hdiutil", e2);
        assert!(said.starts_with("无法启动系统的刻录工具") && said.contains("hdiutil"), "{said}");
    }
}
