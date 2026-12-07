//! Windows burn diagnostics: wire-level CDB JSONL tracer and text trace log helpers.

use super::sptd::{
    is_write_cdb, query_qpc_freq, Failure, Sptd, SCSI_IOCTL_DATA_IN, SCSI_IOCTL_DATA_OUT,
    SCSI_STATUS_BUSY,
};
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Instant;

pub(super) fn open_burn_log(filename: &str) -> Option<BufWriter<File>> {
    open_burn_log_with_fallback(filename, None)
}

pub(super) fn open_burn_log_with_fallback(filename: &str, iso_path: Option<&str>) -> Option<BufWriter<File>> {
    let dir = std::env::var_os("LOCALAPPDATA")
        .and_then(|local| {
            let mut path = PathBuf::from(local);
            path.push("dev.popcornboom.discratcher");
            path.push("burn");
            std::fs::create_dir_all(&path).ok().map(|_| path)
        })
        .or_else(|| {
            iso_path
                .and_then(|p| std::path::Path::new(p).parent().map(PathBuf::from))
                .filter(|p| !p.as_os_str().is_empty())
        })?;
    let path = dir.join(filename);
    OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(path)
        .ok()
        .map(BufWriter::new)
}

pub(super) fn hex_upper_compact(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02X}");
    }
    out
}

pub(super) fn sptd_dir_label(dir: u8) -> &'static str {
    match dir {
        SCSI_IOCTL_DATA_OUT => "out",
        SCSI_IOCTL_DATA_IN => "in",
        _ => "none",
    }
}

#[derive(serde::Serialize)]
struct CdbTraceRecord {
    seq: u64,
    qpc_t0: i64,
    qpc_t1: i64,
    qpc_freq: i64,
    utc100ns: u64,
    elapsed_ms: f64,
    cdb_hex: String,
    dir: &'static str,
    req_len: u32,
    xfer_len: Option<u32>,
    payload_hex: Option<String>,
    scsi_status: Option<u8>,
    sense_hex: Option<String>,
    win32: i32,
}

pub(super) struct CdbTraceCall<'a> {
    pub qpc_t0: i64,
    pub qpc_t1: i64,
    pub utc100ns: u64,
    pub cdb: &'a [u8],
    pub dir: u8,
    pub req_len: u32,
    pub ioctl_ok: bool,
    pub bytes_returned: u32,
    pub scsi_status: u8,
    pub reported_xfer: u32,
    pub sense_info_len: u8,
    pub sense: &'a [u8],
    pub payload: Option<&'a [u8]>,
    pub win32: i32,
}

pub(super) fn format_cdb_trace_jsonl(seq: u64, qpc_freq: i64, call: &CdbTraceCall<'_>) -> String {
    let freq = qpc_freq.max(1);
    let raw_ms = ((call.qpc_t1.saturating_sub(call.qpc_t0)).max(0) as f64 * 1000.0) / (freq as f64);
    let elapsed_ms = (raw_ms * 1000.0).round() / 1000.0;
    let hdr_size = std::mem::size_of::<Sptd>();
    let hdr_valid = call.ioctl_ok && (call.bytes_returned as usize) >= hdr_size;
    let xfer_len = hdr_valid.then_some(call.reported_xfer);
    let status_opt = hdr_valid.then_some(call.scsi_status);
    let sense_hex = if hdr_valid && call.scsi_status != 0 {
        let returned_after_hdr = (call.bytes_returned as usize).saturating_sub(hdr_size);
        let valid_len = returned_after_hdr
            .min(call.sense_info_len as usize)
            .min(call.sense.len());
        (valid_len > 0 && call.sense[..valid_len].iter().any(|&b| b != 0))
            .then(|| hex_upper_compact(&call.sense[..valid_len]))
    } else {
        None
    };
    let payload_hex = if is_write_cdb(call.cdb) || call.req_len == 0 {
        None
    } else {
        call.payload
            .filter(|s| !s.is_empty())
            .map(|s| hex_upper_compact(&s[..s.len().min(64)]))
    };
    let rec = CdbTraceRecord {
        seq,
        qpc_t0: call.qpc_t0,
        qpc_t1: call.qpc_t1,
        qpc_freq: freq,
        utc100ns: call.utc100ns,
        elapsed_ms,
        cdb_hex: hex_upper_compact(call.cdb),
        dir: sptd_dir_label(call.dir),
        req_len: call.req_len,
        xfer_len,
        payload_hex,
        scsi_status: status_opt,
        sense_hex,
        win32: if call.ioctl_ok { 0 } else { call.win32 },
    };
    serde_json::to_string(&rec).unwrap_or_default()
}

struct CdbTraceSession {
    file: BufWriter<File>,
    next_seq: u64,
    qpc_freq: i64,
}

pub(super) static CDB_TRACE_ACTIVE: AtomicBool = AtomicBool::new(false);
static ACTIVE_CDB_TRACE: Mutex<Option<CdbTraceSession>> = Mutex::new(None);

pub(super) fn env_cdb_trace_enabled() -> bool {
    std::env::var("DISCRATCHER_CDB_TRACE").is_ok_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "all"
        )
    })
}

pub(super) struct CdbTraceGuard {
    active: bool,
}

impl CdbTraceGuard {
    pub(super) fn enter(enabled: bool, iso_path: Option<&str>) -> Self {
        if !enabled {
            return Self { active: false };
        }
        let Some(file) = open_burn_log_with_fallback("last-burn-cdb-trace.jsonl", iso_path) else {
            return Self { active: false };
        };
        let session = CdbTraceSession {
            file,
            next_seq: 1,
            qpc_freq: query_qpc_freq(),
        };
        if let Ok(mut slot) = ACTIVE_CDB_TRACE.lock() {
            *slot = Some(session);
            CDB_TRACE_ACTIVE.store(true, Ordering::Release);
            Self { active: true }
        } else {
            Self { active: false }
        }
    }
}

impl Drop for CdbTraceGuard {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        CDB_TRACE_ACTIVE.store(false, Ordering::Release);
        if let Ok(mut slot) = ACTIVE_CDB_TRACE.lock() {
            if let Some(mut session) = slot.take() {
                let _ = session.file.flush();
            }
        }
    }
}

pub(super) fn record_cdb_trace_call(call: &CdbTraceCall<'_>) {
    let Ok(mut guard) = ACTIVE_CDB_TRACE.lock() else {
        return;
    };
    let Some(ref mut session) = *guard else {
        return;
    };
    let seq = session.next_seq;
    session.next_seq = session.next_seq.saturating_add(1);
    let line = format_cdb_trace_jsonl(seq, session.qpc_freq, call);
    if !line.is_empty() {
        let _ = writeln!(session.file, "{line}");
        let is_write = is_write_cdb(call.cdb);
        if !is_write || !call.ioctl_ok || call.scsi_status != 0 || seq % 64 == 0 {
            let _ = session.file.flush();
        }
    }
}

pub(super) fn hex_preview(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().min(32) * 3);
    for (idx, b) in bytes.iter().take(32).enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        out.push_str(&format!("{b:02X}"));
    }
    if bytes.len() > 32 {
        out.push_str(" ...");
    }
    out
}

/// Lightweight burn trace writer (`%LOCALAPPDATA%\dev.popcornboom.discratcher\burn\last-burn-scsi.log`).
pub(super) struct BurnTrace {
    pub(super) file: Option<BufWriter<File>>,
    pub(super) started: Instant,
}

impl BurnTrace {
    pub(super) fn open() -> Self {
        Self { file: open_burn_log("last-burn-scsi.log"), started: Instant::now() }
    }

    pub(super) fn log(&mut self, msg: &str) {
        if let Some(ref mut w) = self.file {
            let secs = self.started.elapsed().as_secs_f64();
            let _ = writeln!(w, "[+{secs:.3}s] {msg}");
            let _ = w.flush();
        }
    }
}

impl Drop for BurnTrace {
    fn drop(&mut self) {
        if let Some(ref mut w) = self.file {
            let _ = w.flush();
        }
    }
}

pub(super) fn format_write10_trace(
    lba: u32,
    blocks: u32,
    req_bytes: u32,
    timeout_s: u32,
    elapsed_ms: u128,
    res: &Result<u32, Failure>,
) -> String {
    match res {
        Ok(xfer) => format!(
            "[SLOW/ERR] WRITE(10) LBA={lba}(0x{lba:x}) blocks={blocks} xfer={xfer}/{req_bytes} timeout={timeout_s}s elapsed={elapsed_ms}ms scsi=0x00 sense=00/00/00 win32=0"
        ),
        Err(f) => {
            if let Some(w) = f.win32 {
                format!(
                    "[SLOW/ERR] WRITE(10) LBA={lba}(0x{lba:x}) blocks={blocks} xfer=NA/{req_bytes} timeout={timeout_s}s elapsed={elapsed_ms}ms scsi=NA sense=NA win32={w}"
                )
            } else {
                let xfer = f
                    .short_transfer
                    .map(|(got, _)| got)
                    .or(f.transferred_bytes)
                    .map_or_else(|| "NA".to_string(), |v| v.to_string());
                let sense = if f.unparsed_sense || f.short_transfer.is_some() || f.scsi_status == SCSI_STATUS_BUSY {
                    "NA".to_string()
                } else {
                    format!("{:02X}/{:02X}/{:02X}", f.sense_key, f.asc, f.ascq)
                };
                format!(
                    "[SLOW/ERR] WRITE(10) LBA={lba}(0x{lba:x}) blocks={blocks} xfer={xfer}/{req_bytes} timeout={timeout_s}s elapsed={elapsed_ms}ms scsi=0x{:02x} sense={sense} win32=0",
                    f.scsi_status
                )
            }
        }
    }
}
