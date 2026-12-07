//! Unit tests for Windows SCSI burn logic, sense decoding, tray locking, and CDB tracing.

use super::super::{mmc, BurnDebugOptions, DvdrWriteMode, WindowsBurnEngine};
use super::dao::{
    build_burn_diag_for_failure, busy_backoff_ms, classify_opc_error, dao_link_size_order,
    finalize_post_sync_close, incremental_mode_page_candidates, is_write_transport_or_ua_abort,
    poll_buffer_capacity_after_first_write, run_opc, run_sync_cache_finalize,
    should_retry_opc_after_reserve, should_retry_write, should_sync_cache_on_write_err,
    wait_ready_after_reserve, write_chunk_with_busy_retry, OpcAction, OpcOutcome, WriteChunkCtx,
    WritePauseStats,
};
use super::growisofs::{
    build_growisofs_args_with_debug, is_growisofs_profile, is_growisofs_transport_abort,
    should_unlock_tray_after_growisofs,
};
use super::locking::{wait_and_verify_post_reload_disc, VolumeDismountState};
use super::sptd::{
    evaluate_sptd_outcome, format_write_failure_with_diag, is_write_cdb, parse_scsi_sense,
    select_transfer_sectors, AlignedBuffer, Failure, ScsiTransport, Sptd, SptdSense,
    ERROR_SEM_TIMEOUT, FINALIZE_TIMEOUT_S, SCSI_IOCTL_DATA_OUT, SCSI_IOCTL_DATA_UNSPECIFIED,
    SCSI_STATUS_BUSY, TEST_UNIT_READY, TEST_WRITE_RELOAD_TIMEOUT_S, UNIT_ATTENTION,
    WRITE_TIMEOUT_S,
};
use super::trace::{format_cdb_trace_jsonl, format_write10_trace, BurnTrace, CdbTraceCall};
use super::{
    burn_with_debug, device_number, drive_letter, effective_opc_and_verify,
    effective_reserve_sectors, effective_write_sectors, list, should_reload_tray_after_test_write,
    should_skip_sync_cache_after_write, DaoBurnError,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn format_write_failure(f: &Failure, lba: u32) -> String {
    format_write_failure_with_diag(f, lba, None)
}

fn build_growisofs_args(
    letter: &str,
    iso: &str,
    speed: u8,
    perform_opc: bool,
    is_blank_dvdr: bool,
    write_mode: DvdrWriteMode,
) -> Vec<String> {
    build_growisofs_args_with_debug(
        letter,
        iso,
        speed,
        perform_opc,
        is_blank_dvdr,
        write_mode,
        &BurnDebugOptions::default(),
    )
}

/// The one test that needs hardware: DISC_HW=1 cargo test -p disc-core. It runs with
/// an empty tray too, because that report has to be right as well.
#[test]
fn real_drive_reports_what_is_in_it() {
    if std::env::var("DISC_HW").is_err() {
        return;
    }
    let drives = list(true);
    assert!(!drives.is_empty(), "没有找到光驱");
    let d = &drives[0];
    eprintln!("{d:#?}");
    assert!(!d.product.is_empty(), "INQUIRY 没有型号");
    assert!(device_number(&d.id).is_some(), "设备编号读不到");
    let letter = drive_letter(&d.id).expect("盘符查不到");
    eprintln!("drive letter: {letter}");
    assert_eq!(device_number(&format!(r"\\.\{letter}")), device_number(&d.id));
    for d in drives.iter().filter(|d| d.media_present) {
        assert!(d.total_sectors > 1000, "有盘却只有 {} 个扇区", d.total_sectors);
        // A DVD names itself, blank or written; a CD keeps no maker and media
        // code in this structure, so it has no code to read.
        if d.media_type.starts_with("DVD") {
            assert!(!d.media_id.is_empty(), "{} holds a disc whose MID cannot be read", d.product);
        }
    }
    if !d.media_present {
        assert_eq!(d.total_sectors, 0, "空仓不该报容量");
        assert_eq!(d.media_type, "None");
    }
}

#[test]
fn select_transfer_sectors_uses_32_sectors_when_aligned_within_limits() {
    assert_eq!(select_transfer_sectors(65_536, 17), 32);
    assert_eq!(select_transfer_sectors(65_536, 16), 16);
    assert_eq!(select_transfer_sectors(32_768, 9), 16);
    assert_eq!(select_transfer_sectors(0, 0), 32);
}

#[test]
fn aligned_buffer_is_4k_page_aligned_and_zeroed() {
    let buf = AlignedBuffer::new_zeroed(32 * 1024);
    assert_eq!((buf.as_slice().as_ptr() as usize) % 4096, 0);
    assert_eq!(buf.as_slice().len(), 32 * 1024);
    assert!(buf.as_slice().iter().all(|&b| b == 0));
}

#[test]
fn failure_write_busy_covers_scsi_busy_and_not_ready_variants() {
    assert!(Failure { scsi_status: SCSI_STATUS_BUSY, ..Default::default() }.write_busy());
    assert!(Failure { sense_key: 0x02, asc: 0x04, ascq: 0x00, ..Default::default() }.write_busy());
    assert!(Failure { sense_key: 0x02, asc: 0x04, ascq: 0x07, ..Default::default() }.write_busy());
    assert!(Failure { sense_key: 0x02, asc: 0x04, ascq: 0x08, ..Default::default() }.write_busy());
    assert!(!Failure { sense_key: 0x05, asc: 0x20, ascq: 0x00, ..Default::default() }.write_busy());
    assert!(!Failure { win32: Some(ERROR_SEM_TIMEOUT), ..Default::default() }.write_busy());
}

#[test]
fn format_write_failure_includes_lba_and_usb_hint_for_sem_timeout() {
    let usb_msg = format_write_failure(&Failure { win32: Some(ERROR_SEM_TIMEOUT), ..Default::default() }, 66_784);
    assert!(usb_msg.contains("LBA 66784"), "got: {usb_msg}");
    assert!(usb_msg.contains("USB"), "got: {usb_msg}");

    let scsi_msg = format_write_failure(&Failure { scsi_status: 0x02, sense_key: 0x03, asc: 0x0C, ascq: 0x00, ..Default::default() }, 128);
    assert!(scsi_msg.contains("LBA 128"), "got: {scsi_msg}");
    assert!(scsi_msg.contains("WOPC"), "got: {scsi_msg}");
    assert!(!scsi_msg.contains("USB"), "got: {scsi_msg}");

    let pca_msg = format_write_failure(&Failure { scsi_status: 0x02, sense_key: 0x03, asc: 0x73, ascq: 0x03, ..Default::default() }, 64);
    assert!(pca_msg.contains("PCA"), "got: {pca_msg}");

    let hw_msg = format_write_failure(&Failure { scsi_status: 0x02, sense_key: 0x04, asc: 0x00, ascq: 0x00, ..Default::default() }, 64);
    assert!(hw_msg.contains("硬件"), "got: {hw_msg}");

    let addr_msg = format_write_failure(&Failure { scsi_status: 0x02, sense_key: 0x05, asc: 0x21, ascq: 0x02, ..Default::default() }, 66_800);
    assert!(addr_msg.contains("地址无效"), "got: {addr_msg}");
}

#[test]
fn dao_link_size_order_prefers_16_when_advertised_by_feature_0021() {
    let real_feat: [u8; 20] = [
        0x00, 0x00, 0x00, 0x10, 0x00, 0x00, 0x00, 0x11,
        0x00, 0x21, 0x0D, 0x08, 0x01, 0x00, 0x07, 0x02,
        0x01, 0x10, 0x00, 0x00,
    ];
    assert_eq!(dao_link_size_order(Some(&real_feat)), [true, false]);
    assert_eq!(dao_link_size_order(None), [false, true]);
    let mut without_16 = real_feat;
    without_16[17] = 0x07;
    assert_eq!(dao_link_size_order(Some(&without_16)), [false, true]);
}

#[test]
fn classify_opc_error_distinguishes_retryable_deferred_unsupported_and_fatal() {
    assert_eq!(
        classify_opc_error(&Failure { sense_key: 0x02, asc: 0x04, ascq: 0x08, ..Default::default() }),
        OpcAction::WaitReady
    );
    assert_eq!(
        classify_opc_error(&Failure { scsi_status: SCSI_STATUS_BUSY, ..Default::default() }),
        OpcAction::RetryOnceAfterReady
    );
    assert_eq!(
        classify_opc_error(&Failure { sense_key: 0x02, asc: 0x04, ascq: 0x00, ..Default::default() }),
        OpcAction::RetryOnceAfterReady
    );
    assert_eq!(
        classify_opc_error(&Failure { sense_key: 0x05, asc: 0x2C, ascq: 0x00, ..Default::default() }),
        OpcAction::DeferAfterReserve
    );
    assert_eq!(
        classify_opc_error(&Failure { sense_key: 0x05, asc: 0x20, ascq: 0x00, ..Default::default() }),
        OpcAction::UnsupportedSkip
    );
    assert_eq!(
        classify_opc_error(&Failure { sense_key: 0x05, asc: 0x26, ascq: 0x00, ..Default::default() }),
        OpcAction::UnsupportedSkip
    );
    assert!(matches!(
        classify_opc_error(&Failure { sense_key: 0x03, asc: 0x73, ascq: 0x03, ..Default::default() }),
        OpcAction::Fatal(_)
    ));
    assert!(matches!(
        classify_opc_error(&Failure { sense_key: 0x03, asc: 0x0C, ascq: 0x00, ..Default::default() }),
        OpcAction::Fatal(_)
    ));
    assert!(matches!(
        classify_opc_error(&Failure { sense_key: 0x04, asc: 0x00, ascq: 0x00, ..Default::default() }),
        OpcAction::Fatal(_)
    ));
    assert!(matches!(
        classify_opc_error(&Failure { win32: Some(ERROR_SEM_TIMEOUT), ..Default::default() }),
        OpcAction::Fatal(_)
    ));
    assert!(matches!(
        classify_opc_error(&Failure { sense_key: 0x05, asc: 0x21, ascq: 0x00, ..Default::default() }),
        OpcAction::Fatal(_)
    ));
    assert!(matches!(
        classify_opc_error(&Failure { sense_key: 0x0B, asc: 0x00, ascq: 0x00, ..Default::default() }),
        OpcAction::Fatal(_)
    ));
}

#[test]
fn incremental_mode_page_candidates_prioritize_link_size_16_when_advertised() {
    let with_16 = incremental_mode_page_candidates(true);
    assert_eq!(with_16.first(), Some(&(0x60, 0x05, 0x10, 0)));
    assert_eq!(with_16.last(), Some(&(0x40, 0xC4, 0x00, 0)));

    let without_16 = incremental_mode_page_candidates(false);
    assert_eq!(without_16.first(), Some(&(0x40, 0x05, 0x00, 0)));
    assert_eq!(without_16.last(), Some(&(0x60, 0x25, 0x10, 16)));
}

#[test]
fn opc_and_pause_diagnostics_format_cleanly() {
    assert_eq!(OpcOutcome::Done { elapsed_ms: 13_200 }.summary(), "OPC 13.2s");
    assert_eq!(OpcOutcome::Done { elapsed_ms: 250 }.summary(), "OPC 0.2s(秒回)");
    assert_eq!(OpcOutcome::Deferred.summary(), "OPC 延迟未执行");
    assert_eq!(OpcOutcome::Unsupported.summary(), "OPC 不支持");
    assert_eq!(OpcOutcome::Disabled.summary(), "OPC 已关闭");

    let mut stats = WritePauseStats::default();
    assert_eq!(stats.summary(), None);
    stats.record(66_784, 8_100, 32, (0x02, 0x04, 0x08));
    stats.record(83_776, 10_900, 44, (0x02, 0x04, 0x08));
    let summary = stats.summary().unwrap();
    assert!(summary.contains("2 次"), "got: {summary}");
    assert!(summary.contains("LBA 83776"), "got: {summary}");
    assert!(summary.contains("02/04/08"), "got: {summary}");

    let msg = format_write_failure_with_diag(
        &Failure { scsi_status: 0x02, sense_key: 0x03, asc: 0x0C, ascq: 0x00, ..Default::default() },
        117_808,
        Some("模式 Incremental；OPC 13.2s"),
    );
    assert!(msg.contains("LBA 117808"), "got: {msg}");
    assert!(msg.contains("模式 Incremental；OPC 13.2s"), "got: {msg}");
}

#[test]
fn busy_backoff_matches_imgburn_leadin_and_data_zone_pacing() {
    for leadin_lba in [0u32, 256, 671] {
        assert_eq!(busy_backoff_ms(0, leadin_lba), 0);
        assert_eq!(busy_backoff_ms(23, leadin_lba), 0);
        assert_eq!(busy_backoff_ms(24, leadin_lba), 5);
        assert_eq!(busy_backoff_ms(48, leadin_lba), 5);
        assert_eq!(busy_backoff_ms(49, leadin_lba), 10);
        assert_eq!(busy_backoff_ms(98, leadin_lba), 10);
        assert_eq!(busy_backoff_ms(99, leadin_lba), 20);
        assert_eq!(busy_backoff_ms(500, leadin_lba), 20);
    }

    for data_lba in [672u32, 66_784] {
        assert_eq!(busy_backoff_ms(0, data_lba), 0);
        assert_eq!(busy_backoff_ms(49, data_lba), 0);
        assert_eq!(busy_backoff_ms(50, data_lba), 1);
        assert_eq!(busy_backoff_ms(99, data_lba), 1);
        assert_eq!(busy_backoff_ms(100, data_lba), 5);
        assert_eq!(busy_backoff_ms(500, data_lba), 5);
    }

    for lba in [0u32, 256, 671, 672, 66_784] {
        for attempt in [0u32, 24, 49, 99, 500] {
            let ms = busy_backoff_ms(attempt, lba);
            assert!(ms <= 20, "lba={lba} attempt={attempt} gave unexpected {ms}ms");
            assert_ne!(ms, 250);
        }
    }
}

#[test]
fn incremental_early_stall_adds_dao_fallback_hint() {
    let stats = WritePauseStats::default();
    let opc = OpcOutcome::Done { elapsed_ms: 12_500 };
    let normal_err = Failure { scsi_status: 0x02, sense_key: 0x03, asc: 0x0C, ascq: 0x00, ..Default::default() };
    let timeout_err = Failure { win32: Some(ERROR_SEM_TIMEOUT), ..Default::default() };

    let inc_early = build_burn_diag_for_failure(DvdrWriteMode::Incremental, &opc, &stats, 608, &normal_err);
    assert!(inc_early.contains("不兼容增量模式"), "got: {inc_early}");

    let inc_timeout = build_burn_diag_for_failure(DvdrWriteMode::Incremental, &opc, &stats, 50_000, &timeout_err);
    assert!(inc_timeout.contains("不兼容增量模式"), "got: {inc_timeout}");

    let dao_early = build_burn_diag_for_failure(DvdrWriteMode::Dao, &opc, &stats, 608, &normal_err);
    assert!(!dao_early.contains("不兼容增量模式"), "got: {dao_early}");

    let dao_timeout = build_burn_diag_for_failure(DvdrWriteMode::Dao, &opc, &stats, 50_000, &timeout_err);
    assert!(!dao_timeout.contains("不兼容增量模式"), "got: {dao_timeout}");
}

#[test]
fn aligned_buffer_from_slice_preserves_bytes_and_alignment() {
    let payload: Vec<u8> = (0..60).map(|i| (i * 3 + 7) as u8).collect();
    let buf = AlignedBuffer::from_slice(&payload);
    assert_eq!((buf.as_slice().as_ptr() as usize) % 4096, 0);
    assert_eq!(buf.as_slice(), payload.as_slice());
}

#[test]
fn growisofs_args_and_profiles_match_dvdr_dao_expectations() {
    assert!(is_growisofs_profile(0x0011));
    assert!(is_growisofs_profile(0x001B));
    assert!(!is_growisofs_profile(0x0009));

    let dao = build_growisofs_args("G:", r"C:\iso\holo.iso", 8, true, true, DvdrWriteMode::Dao);
    assert!(dao.contains(&"-dvd-compat".to_string()));
    assert!(dao.contains(&"-use-the-force-luke=dao".to_string()));
    assert!(dao.contains(&"-use-the-force-luke=bufsize:32m".to_string()));
    assert!(!dao.contains(&"-use-the-force-luke=noopc".to_string()));
    assert!(dao.contains(&"-speed=8".to_string()));
    assert_eq!(&dao[dao.len() - 2..], &["-Z".to_string(), r"G:=C:\iso\holo.iso".to_string()]);

    let inc_noopc = build_growisofs_args("G:", "test.iso", 4, false, true, DvdrWriteMode::Incremental);
    assert!(!inc_noopc.contains(&"-use-the-force-luke=dao".to_string()));
    assert!(inc_noopc.contains(&"-use-the-force-luke=noopc".to_string()));
}

#[test]
fn should_retry_opc_after_reserve_retries_fast_or_deferred_opc() {
    assert!(should_retry_opc_after_reserve(&OpcOutcome::Deferred));
    assert!(should_retry_opc_after_reserve(&OpcOutcome::Done { elapsed_ms: 0 }));
    assert!(should_retry_opc_after_reserve(&OpcOutcome::Done { elapsed_ms: 999 }));
    assert!(!should_retry_opc_after_reserve(&OpcOutcome::Done { elapsed_ms: 1000 }));
    assert!(!should_retry_opc_after_reserve(&OpcOutcome::Done { elapsed_ms: 13_000 }));
    assert!(!should_retry_opc_after_reserve(&OpcOutcome::Unsupported));
    assert!(!should_retry_opc_after_reserve(&OpcOutcome::Disabled));
}

#[test]
fn write_timeout_and_safety_invariants_forbid_resend_on_121_or_unit_attention() {
    assert!(WRITE_TIMEOUT_S >= 600, "WRITE_TIMEOUT_S={WRITE_TIMEOUT_S}");

    let sem_timeout = Failure { win32: Some(ERROR_SEM_TIMEOUT), ..Default::default() };
    assert!(!sem_timeout.write_busy());
    assert!(!sem_timeout.in_progress());
    assert!(!sem_timeout.retryable());
    assert!(!should_retry_write(&sem_timeout));
    assert!(is_write_transport_or_ua_abort(&sem_timeout));

    let sem_with_ua = Failure {
        win32: Some(ERROR_SEM_TIMEOUT),
        scsi_status: 0x02,
        sense_key: UNIT_ATTENTION,
        asc: 0x29,
        ascq: 0x00,
        ..Default::default()
    };
    assert!(!sem_with_ua.write_busy());
    assert!(!sem_with_ua.retryable());
    assert!(!should_retry_write(&sem_with_ua));

    let bus_reset_ua = Failure {
        scsi_status: 0x02,
        sense_key: UNIT_ATTENTION,
        asc: 0x29,
        ascq: 0x00,
        ..Default::default()
    };
    assert!(!bus_reset_ua.write_busy());
    assert!(!bus_reset_ua.in_progress());
    assert!(!should_retry_write(&bus_reset_ua));
    assert!(is_write_transport_or_ua_abort(&bus_reset_ua));

    let media_changed_ua = Failure {
        scsi_status: 0x02,
        sense_key: UNIT_ATTENTION,
        asc: 0x28,
        ascq: 0x00,
        ..Default::default()
    };
    assert!(!media_changed_ua.write_busy());
    assert!(!should_retry_write(&media_changed_ua));

    let long_write = Failure {
        scsi_status: 0x02,
        sense_key: 0x02,
        asc: 0x04,
        ascq: 0x08,
        ..Default::default()
    };
    assert!(should_retry_write(&long_write));
    assert!(!is_write_transport_or_ua_abort(&long_write));
}

#[test]
fn format_write10_trace_records_lba_hex_xfer_residue_na_on_win32_and_sense() {
    let slow_ok = format_write10_trace(66_784, 32, 65_536, 600, 812, &Ok(65_536));
    assert_eq!(
        slow_ok,
        "[SLOW/ERR] WRITE(10) LBA=66784(0x104e0) blocks=32 xfer=65536/65536 timeout=600s elapsed=812ms scsi=0x00 sense=00/00/00 win32=0"
    );

    let err_121 = format_write10_trace(
        66_784,
        32,
        65_536,
        600,
        600_001,
        &Err(Failure { win32: Some(ERROR_SEM_TIMEOUT), ..Default::default() }),
    );
    assert_eq!(
        err_121,
        "[SLOW/ERR] WRITE(10) LBA=66784(0x104e0) blocks=32 xfer=NA/65536 timeout=600s elapsed=600001ms scsi=NA sense=NA win32=121"
    );
    assert!(!err_121.contains("scsi=0x00"));
    assert!(!err_121.contains("sense=00/00/00"));

    let err_short = format_write10_trace(
        66_784,
        32,
        65_536,
        600,
        45,
        &Err(Failure {
            scsi_status: 0x00,
            transferred_bytes: Some(32_768),
            short_transfer: Some((32_768, 65_536)),
            ..Default::default()
        }),
    );
    assert_eq!(
        err_short,
        "[SLOW/ERR] WRITE(10) LBA=66784(0x104e0) blocks=32 xfer=32768/65536 timeout=600s elapsed=45ms scsi=0x00 sense=NA win32=0"
    );

    let err_unparsed = format_write10_trace(
        66_784,
        32,
        65_536,
        600,
        15,
        &Err(Failure {
            scsi_status: 0x02,
            unparsed_sense: true,
            transferred_bytes: Some(0),
            ..Default::default()
        }),
    );
    assert_eq!(
        err_unparsed,
        "[SLOW/ERR] WRITE(10) LBA=66784(0x104e0) blocks=32 xfer=0/65536 timeout=600s elapsed=15ms scsi=0x02 sense=NA win32=0"
    );

    let err_wopc = format_write10_trace(
        66_784,
        32,
        65_536,
        600,
        95_600,
        &Err(Failure {
            scsi_status: 0x02,
            sense_key: 0x03,
            asc: 0x0C,
            ascq: 0x00,
            transferred_bytes: Some(0),
            ..Default::default()
        }),
    );
    assert_eq!(
        err_wopc,
        "[SLOW/ERR] WRITE(10) LBA=66784(0x104e0) blocks=32 xfer=0/65536 timeout=600s elapsed=95600ms scsi=0x02 sense=03/0C/00 win32=0"
    );
}

#[test]
fn parse_scsi_sense_and_sptd_outcome_handle_fixed_descriptor_and_unparsed_formats() {
    let mut fixed_sksv = [0u8; 18];
    fixed_sksv[0] = 0x70;
    fixed_sksv[2] = 0x02;
    fixed_sksv[7] = 0x0A;
    fixed_sksv[12] = 0x04;
    fixed_sksv[13] = 0x08;
    fixed_sksv[15] = 0x80;
    fixed_sksv[16] = 0x40;
    fixed_sksv[17] = 0x00;
    assert_eq!(parse_scsi_sense(&fixed_sksv), Some((0x02, 0x04, 0x08, Some(0x4000))));

    let mut fixed_valid_bit = [0u8; 18];
    fixed_valid_bit[0] = 0xF0;
    fixed_valid_bit[2] = 0x06;
    fixed_valid_bit[12] = 0x29;
    fixed_valid_bit[13] = 0x00;
    assert_eq!(parse_scsi_sense(&fixed_valid_bit), Some((0x06, 0x29, 0x00, None)));

    let mut fixed_deferred = [0u8; 14];
    fixed_deferred[0] = 0x71;
    fixed_deferred[2] = 0x03;
    fixed_deferred[12] = 0x0C;
    fixed_deferred[13] = 0x00;
    assert_eq!(parse_scsi_sense(&fixed_deferred), Some((0x03, 0x0C, 0x00, None)));

    let full_ret = std::mem::size_of::<SptdSense>() as u32;
    let hdr_only = std::mem::size_of::<Sptd>() as u32;

    let desc_ua = [0x72u8, 0x06, 0x29, 0x00, 0, 0, 0, 0];
    let desc_err = evaluate_sptd_outcome(&mmc::write10(66_784, 32), SCSI_IOCTL_DATA_OUT, 65_536, hdr_only + 8, 0x02, 0, 8, &desc_ua)
        .expect_err("descriptor CHECK CONDITION must fail");
    assert_eq!((desc_err.sense_key, desc_err.asc, desc_err.ascq), (UNIT_ATTENTION, 0x29, 0x00));
    assert!(!desc_err.unparsed_sense);
    assert!(is_write_transport_or_ua_abort(&desc_err));
    assert!(!should_retry_write(&desc_err));
    assert!(!desc_err.write_busy());

    let desc_sksv = [
        0x73u8, 0x02, 0x04, 0x08, 0, 0, 0, 0x08,
        0x02, 0x06, 0, 0, 0x80, 0x20, 0x00, 0,
    ];
    assert_eq!(parse_scsi_sense(&desc_sksv), Some((0x02, 0x04, 0x08, Some(0x2000))));

    assert_eq!(parse_scsi_sense(&[]), None);
    assert_eq!(parse_scsi_sense(&[0x70, 0x00, 0x02]), None);
    assert_eq!(parse_scsi_sense(&[0x72, 0x06, 0x29]), None);
    assert_eq!(parse_scsi_sense(&[0x00; 18]), None);

    let truncated_hdr = evaluate_sptd_outcome(&mmc::write10(66_784, 32), SCSI_IOCTL_DATA_OUT, 65_536, hdr_only - 1, 0x00, 65_536, 32, &[0u8; 32])
        .expect_err("truncated SPTD header must never be treated as GOOD");
    assert!(truncated_hdr.unparsed_sense);
    assert!(is_write_transport_or_ua_abort(&truncated_hdr));

    let no_returned_sense = evaluate_sptd_outcome(&mmc::write10(66_784, 32), SCSI_IOCTL_DATA_OUT, 65_536, hdr_only, 0x02, 0, 32, &fixed_sksv)
        .expect_err("CHECK CONDITION with zero returned sense bytes beyond header must fail closed");
    assert!(no_returned_sense.unparsed_sense);
    assert!(is_write_transport_or_ua_abort(&no_returned_sense));

    let unparsed = evaluate_sptd_outcome(&mmc::write10(66_784, 32), SCSI_IOCTL_DATA_OUT, 65_536, full_ret, 0x02, 0, 0, &[0u8; 32])
        .expect_err("zero-sense CHECK CONDITION must fail closed");
    assert!(unparsed.unparsed_sense);
    assert!(!unparsed.write_busy());
    assert!(!unparsed.in_progress());
    assert!(!unparsed.retryable());
    assert!(!should_retry_write(&unparsed));
    assert!(is_write_transport_or_ua_abort(&unparsed));

    let busy = evaluate_sptd_outcome(&mmc::write10(66_784, 32), SCSI_IOCTL_DATA_OUT, 65_536, hdr_only, SCSI_STATUS_BUSY, 0, 0, &[0u8; 32])
        .expect_err("SCSI BUSY must remain retryable");
    assert!(!busy.unparsed_sense);
    assert!(busy.write_busy());
    assert!(should_retry_write(&busy));
    assert!(!is_write_transport_or_ua_abort(&busy));
}

#[test]
fn short_data_out_is_enforced_for_write_cdbs_only() {
    assert!(is_write_cdb(&mmc::write10(0, 32)));
    assert!(is_write_cdb(&[0xAA, 0, 0, 0, 0, 0, 0, 0, 0, 32, 0, 0]));
    assert!(is_write_cdb(&[0x2E, 0, 0, 0, 0, 0, 0, 0, 32, 0]));
    assert!(!is_write_cdb(&mmc::mode_select_10(60)));
    assert!(!is_write_cdb(&mmc::set_streaming_cdb(28)));
    assert!(!is_write_cdb(&mmc::send_opc(true)));
    assert!(!is_write_cdb(&TEST_UNIT_READY));

    let hdr_only = std::mem::size_of::<Sptd>() as u32;
    let short_w = evaluate_sptd_outcome(&mmc::write10(66_784, 32), SCSI_IOCTL_DATA_OUT, 65_536, hdr_only, 0x00, 32_768, 32, &[0u8; 32])
        .expect_err("short WRITE(10) DATA_OUT must fail");
    assert_eq!(short_w.short_transfer, Some((32_768, 65_536)));
    assert!(!short_w.write_busy());
    assert!(!should_retry_write(&short_w));
    assert!(is_write_transport_or_ua_abort(&short_w));
    assert!(short_w.text(0x2A).contains("32768/65536"));

    assert_eq!(
        evaluate_sptd_outcome(&mmc::mode_select_10(60), SCSI_IOCTL_DATA_OUT, 60, hdr_only, 0x00, 0, 32, &[0u8; 32])
            .expect("MODE SELECT with residual transfer length must not false-abort"),
        0
    );
    assert_eq!(
        evaluate_sptd_outcome(&mmc::set_streaming_cdb(28), SCSI_IOCTL_DATA_OUT, 28, hdr_only, 0x00, 0, 32, &[0u8; 32])
            .expect("SET STREAMING with residual transfer length must not false-abort"),
        0
    );
}

#[test]
fn transport_abort_during_busy_wait_never_sends_sync_cache_even_when_cancelled() {
    use std::collections::VecDeque;

    enum Step {
        WriteErr { cancel_too: bool, err: Failure },
        ExecErr { cancel_too: bool, err: Failure },
    }

    struct FakeScsi<'a> {
        steps: VecDeque<Step>,
        ops: Vec<u8>,
        cancel: &'a AtomicBool,
    }

    impl ScsiTransport for FakeScsi<'_> {
        fn exec_once(&mut self, cdb: &[u8], _data: Option<&mut [u8]>, _timeout_s: u32) -> Result<(), Failure> {
            self.ops.push(cdb[0]);
            match self.steps.pop_front().expect("unexpected exec_once call") {
                Step::ExecErr { cancel_too, err } => {
                    if cancel_too {
                        self.cancel.store(true, Ordering::Relaxed);
                    }
                    Err(err)
                }
                Step::WriteErr { .. } => panic!("expected exec_once step, got WriteErr"),
            }
        }

        fn exec_write_once(&mut self, cdb: &[u8], _data: &mut [u8], _timeout_s: u32) -> Result<u32, Failure> {
            self.ops.push(cdb[0]);
            match self.steps.pop_front().expect("unexpected exec_write_once call") {
                Step::WriteErr { cancel_too, err } => {
                    if cancel_too {
                        self.cancel.store(true, Ordering::Relaxed);
                    }
                    Err(err)
                }
                _ => panic!("expected WriteErr step"),
            }
        }

        fn sync_cache_immed(&mut self) {
            self.ops.push(0x35);
        }
    }

    let long_write = Failure { scsi_status: 0x02, sense_key: 0x02, asc: 0x04, ascq: 0x08, ..Default::default() };
    let mut chunk = AlignedBuffer::new_zeroed(65_536);
    let mut trace = BurnTrace { file: None, started: Instant::now() };
    let opc = OpcOutcome::Done { elapsed_ms: 13_000 };

    // Scenario A: 3x 02/04/08 at LBA 66,784 (>= 672) -> zero TUR/0x5C -> 4th WRITE(10) sets cancel=true and fails with Win32 121.
    let cancel_a = AtomicBool::new(false);
    let mut stats_a = WritePauseStats::default();
    let mut fake_a = FakeScsi {
        steps: VecDeque::from(vec![
            Step::WriteErr { cancel_too: false, err: long_write },
            Step::WriteErr { cancel_too: false, err: long_write },
            Step::WriteErr { cancel_too: false, err: long_write },
            Step::WriteErr {
                cancel_too: true,
                err: Failure { win32: Some(ERROR_SEM_TIMEOUT), ..Default::default() },
            },
        ]),
        ops: Vec::new(),
        cancel: &cancel_a,
    };
    let mut ctx_a = WriteChunkCtx {
        reserve_sectors: 2_295_104,
        write_mode: DvdrWriteMode::Dao,
        opc_outcome: &opc,
        pause_stats: &mut stats_a,
        smoothed_mb_s: 11.0,
        cancel: &cancel_a,
        trace: &mut trace,
        on_progress: &|_, _| {},
    };
    let res_a = write_chunk_with_busy_retry(
        &mut fake_a,
        66_784,
        32,
        chunk.as_mut_slice(),
        &mut ctx_a,
    );
    assert!(matches!(res_a, Err(DaoBurnError::TransportAbort(_))), "got: {res_a:?}");
    assert!(!should_sync_cache_on_write_err(res_a.as_ref().unwrap_err()));
    assert_eq!(fake_a.ops, vec![0x2A, 0x2A, 0x2A, 0x2A]);
    assert!(!fake_a.ops.contains(&0x00));
    assert!(!fake_a.ops.contains(&0x5C));
    assert!(!fake_a.ops.contains(&0x35));

    // Scenario B: 3x 02/04/08 at LBA 66,784 -> zero TUR/0x5C -> 4th WRITE(10) sets cancel=true and fails with descriptor 72 06 29 00.
    let hdr_only = std::mem::size_of::<Sptd>() as u32;
    let desc_ua = evaluate_sptd_outcome(&TEST_UNIT_READY, SCSI_IOCTL_DATA_UNSPECIFIED, 0, hdr_only + 8, 0x02, 0, 8, &[0x72, 0x06, 0x29, 0x00, 0, 0, 0, 0])
        .unwrap_err();
    let cancel_b = AtomicBool::new(false);
    let mut stats_b = WritePauseStats::default();
    let mut fake_b = FakeScsi {
        steps: VecDeque::from(vec![
            Step::WriteErr { cancel_too: false, err: long_write },
            Step::WriteErr { cancel_too: false, err: long_write },
            Step::WriteErr { cancel_too: false, err: long_write },
            Step::WriteErr { cancel_too: true, err: desc_ua },
        ]),
        ops: Vec::new(),
        cancel: &cancel_b,
    };
    let mut ctx_b = WriteChunkCtx {
        reserve_sectors: 2_295_104,
        write_mode: DvdrWriteMode::Dao,
        opc_outcome: &opc,
        pause_stats: &mut stats_b,
        smoothed_mb_s: 11.0,
        cancel: &cancel_b,
        trace: &mut trace,
        on_progress: &|_, _| {},
    };
    let res_b = write_chunk_with_busy_retry(
        &mut fake_b,
        66_784,
        32,
        chunk.as_mut_slice(),
        &mut ctx_b,
    );
    assert!(matches!(res_b, Err(DaoBurnError::TransportAbort(_))), "got: {res_b:?}");
    assert_eq!(fake_b.ops, vec![0x2A, 0x2A, 0x2A, 0x2A]);
    assert!(!fake_b.ops.contains(&0x00));
    assert!(!fake_b.ops.contains(&0x5C));
    assert!(!fake_b.ops.contains(&0x35));

    // Scenario C: Short WRITE(10) with cancel=true toggled mid-write -> TransportAbort, zero SYNC CACHE.
    let short_err = evaluate_sptd_outcome(&mmc::write10(66_784, 32), SCSI_IOCTL_DATA_OUT, 65_536, hdr_only, 0x00, 32_768, 32, &[0u8; 32])
        .unwrap_err();
    let cancel_c = AtomicBool::new(false);
    let mut stats_c = WritePauseStats::default();
    let mut fake_c = FakeScsi {
        steps: VecDeque::from(vec![Step::WriteErr { cancel_too: true, err: short_err }]),
        ops: Vec::new(),
        cancel: &cancel_c,
    };
    let mut ctx_c = WriteChunkCtx {
        reserve_sectors: 2_295_104,
        write_mode: DvdrWriteMode::Dao,
        opc_outcome: &opc,
        pause_stats: &mut stats_c,
        smoothed_mb_s: 11.0,
        cancel: &cancel_c,
        trace: &mut trace,
        on_progress: &|_, _| {},
    };
    let res_c = write_chunk_with_busy_retry(
        &mut fake_c,
        66_784,
        32,
        chunk.as_mut_slice(),
        &mut ctx_c,
    );
    assert!(matches!(res_c, Err(DaoBurnError::TransportAbort(_))), "got: {res_c:?}");
    assert_eq!(fake_c.ops, vec![0x2A]);

    // Scenario D: Clean user cancellation with no transport error -> Cancelled, SYNC CACHE sent once.
    let cancel_d = AtomicBool::new(false);
    let mut stats_d = WritePauseStats::default();
    let mut fake_d = FakeScsi {
        steps: VecDeque::from(vec![Step::WriteErr { cancel_too: true, err: long_write }]),
        ops: Vec::new(),
        cancel: &cancel_d,
    };
    let mut ctx_d = WriteChunkCtx {
        reserve_sectors: 2_295_104,
        write_mode: DvdrWriteMode::Dao,
        opc_outcome: &opc,
        pause_stats: &mut stats_d,
        smoothed_mb_s: 11.0,
        cancel: &cancel_d,
        trace: &mut trace,
        on_progress: &|_, _| {},
    };
    let res_d = write_chunk_with_busy_retry(
        &mut fake_d,
        66_784,
        32,
        chunk.as_mut_slice(),
        &mut ctx_d,
    );
    assert_eq!(res_d, Err(DaoBurnError::Cancelled));
    assert_eq!(fake_d.ops, vec![0x2A, 0x35]);

    // Scenario E: Post-RESERVE wait_ready_after_reserve aborts on UA without swallowing it.
    let cancel_e = AtomicBool::new(false);
    let mut fake_e = FakeScsi {
        steps: VecDeque::from(vec![Step::ExecErr { cancel_too: false, err: desc_ua }]),
        ops: Vec::new(),
        cancel: &cancel_e,
    };
    let res_e = wait_ready_after_reserve(&mut fake_e, &cancel_e, Duration::from_secs(5));
    assert!(matches!(res_e, Err(DaoBurnError::TransportAbort(_))), "got: {res_e:?}");
    assert_eq!(fake_e.ops, vec![0x00]);
}

#[test]
fn volume_dismount_state_labels_distinguish_skipped_from_failed_and_ok() {
    assert_eq!(VolumeDismountState::NotOpened.label(), "no_vol");
    assert_eq!(VolumeDismountState::SkippedLockFailed.label(), "skipped");
    assert_eq!(VolumeDismountState::Dismounted.label(), "ok");
    assert_eq!(VolumeDismountState::Failed.label(), "failed");
}

#[test]
fn write_retries_direct_without_tur_or_0x5c_and_post_lba0_0x5c_probe_matches_imgburn() {
    use std::collections::VecDeque;

    enum Step {
        WriteOk(u32),
        WriteErr(Failure),
        BufCapOk([u8; 12]),
        BufCapErr(Failure),
    }

    struct WriteAndCapFake {
        steps: VecDeque<Step>,
        ops: Vec<u8>,
    }

    impl ScsiTransport for WriteAndCapFake {
        fn exec_once(&mut self, cdb: &[u8], data: Option<&mut [u8]>, _timeout_s: u32) -> Result<(), Failure> {
            self.ops.push(cdb[0]);
            match self.steps.pop_front().expect("unexpected exec_once") {
                Step::BufCapOk(reply) => {
                    assert_eq!(cdb[0], 0x5C);
                    let out = data.expect("0x5C buffer");
                    out[..12].copy_from_slice(&reply);
                    Ok(())
                }
                Step::BufCapErr(err) => {
                    assert_eq!(cdb[0], 0x5C);
                    Err(err)
                }
                _ => panic!("expected BufCap step"),
            }
        }

        fn exec_write_once(&mut self, cdb: &[u8], _data: &mut [u8], _timeout_s: u32) -> Result<u32, Failure> {
            self.ops.push(cdb[0]);
            match self.steps.pop_front().expect("unexpected exec_write_once") {
                Step::WriteOk(n) => Ok(n),
                Step::WriteErr(e) => Err(e),
                _ => panic!("expected Write step"),
            }
        }

        fn sync_cache_immed(&mut self) {
            self.ops.push(0x35);
        }
    }

    let long_write = Failure { scsi_status: 0x02, sense_key: 0x02, asc: 0x04, ascq: 0x08, ..Default::default() };
    let mut chunk = AlignedBuffer::new_zeroed(65_536);
    let mut cap_buf = AlignedBuffer::new_zeroed(12);
    let mut trace = BurnTrace { file: None, started: Instant::now() };
    let opc = OpcOutcome::Disabled;
    let cancel = AtomicBool::new(false);

    // 1. Lead-In (LBA 256): 4x 02/04/08 -> retries WRITE(10) directly with ZERO TUR and ZERO 0x5C!
    let mut fake_leadin = WriteAndCapFake {
        steps: VecDeque::from(vec![
            Step::WriteErr(long_write),
            Step::WriteErr(long_write),
            Step::WriteErr(long_write),
            Step::WriteErr(long_write),
            Step::WriteOk(65_536),
        ]),
        ops: Vec::new(),
    };
    let mut stats = WritePauseStats::default();
    let mut leadin_ctx = WriteChunkCtx {
        reserve_sectors: 2_295_104,
        write_mode: DvdrWriteMode::Dao,
        opc_outcome: &opc,
        pause_stats: &mut stats,
        smoothed_mb_s: 0.0,
        cancel: &cancel,
        trace: &mut trace,
        on_progress: &|_, _| {},
    };
    write_chunk_with_busy_retry(&mut fake_leadin, 256, 32, chunk.as_mut_slice(), &mut leadin_ctx)
        .expect("Lead-In chunk at LBA 256 should succeed without TUR or 0x5C");
    assert_eq!(fake_leadin.ops, vec![0x2A, 0x2A, 0x2A, 0x2A, 0x2A]);

    // 2. Data Zone (LBA 672): 3x 02/04/08 -> retries WRITE(10) directly with ZERO TUR and ZERO 0x5C!
    let mut fake_data = WriteAndCapFake {
        steps: VecDeque::from(vec![
            Step::WriteErr(long_write),
            Step::WriteErr(long_write),
            Step::WriteErr(long_write),
            Step::WriteOk(65_536),
        ]),
        ops: Vec::new(),
    };
    let mut data_ctx = WriteChunkCtx {
        reserve_sectors: 2_295_104,
        write_mode: DvdrWriteMode::Dao,
        opc_outcome: &opc,
        pause_stats: &mut stats,
        smoothed_mb_s: 11.0,
        cancel: &cancel,
        trace: &mut trace,
        on_progress: &|_, _| {},
    };
    write_chunk_with_busy_retry(&mut fake_data, 672, 32, chunk.as_mut_slice(), &mut data_ctx)
        .expect("Data-Zone chunk at LBA 672 should retry WRITE(10) directly without TUR or 0x5C");
    assert_eq!(fake_data.ops, vec![0x2A, 0x2A, 0x2A, 0x2A]);

    // 3a. Post-LBA 0 0x5C probe retries 02/04/08 cleanly and returns Ok(()) when drive responds.
    let mut fake_cap_ok = WriteAndCapFake {
        steps: VecDeque::from(vec![
            Step::BufCapErr(long_write),
            Step::BufCapOk([0x00, 0x0A, 0, 0, 0x00, 0x13, 0xF8, 0x00, 0x00, 0x02, 0x00, 0x00]),
        ]),
        ops: Vec::new(),
    };
    poll_buffer_capacity_after_first_write(&mut fake_cap_ok, &mut cap_buf, &cancel, &mut trace, Duration::from_secs(5))
        .expect("post-LBA0 0x5C probe should retry 02/04/08 and succeed");
    assert_eq!(fake_cap_ok.ops, vec![0x5C, 0x5C]);
    assert_eq!(mmc::parse_buffer_capacity(cap_buf.as_slice()), Some((1_308_672, 131_072)));

    // 3b. Post-LBA 0 0x5C aborts with TransportAbort on 72 06 29 00 or Win32 121 (zero 0x35).
    let hdr_only = std::mem::size_of::<Sptd>() as u32;
    let desc_ua = evaluate_sptd_outcome(&mmc::read_buffer_capacity(), SCSI_IOCTL_DATA_UNSPECIFIED, 0, hdr_only + 8, 0x02, 0, 8, &[0x72, 0x06, 0x29, 0x00, 0, 0, 0, 0])
        .unwrap_err();
    let mut fake_cap_ua = WriteAndCapFake {
        steps: VecDeque::from(vec![Step::BufCapErr(desc_ua)]),
        ops: Vec::new(),
    };
    let ua_res = poll_buffer_capacity_after_first_write(&mut fake_cap_ua, &mut cap_buf, &cancel, &mut trace, Duration::from_secs(5));
    assert!(matches!(ua_res, Err(DaoBurnError::TransportAbort(_))), "got: {ua_res:?}");
    assert_eq!(fake_cap_ua.ops, vec![0x5C]);

    let mut fake_cap_121 = WriteAndCapFake {
        steps: VecDeque::from(vec![Step::BufCapErr(Failure { win32: Some(ERROR_SEM_TIMEOUT), ..Default::default() })]),
        ops: Vec::new(),
    };
    let w121_res = poll_buffer_capacity_after_first_write(&mut fake_cap_121, &mut cap_buf, &cancel, &mut trace, Duration::from_secs(5));
    assert!(matches!(w121_res, Err(DaoBurnError::TransportAbort(_))), "got: {w121_res:?}");
    assert_eq!(fake_cap_121.ops, vec![0x5C]);

    // 3c. Post-LBA 0 0x5C ignores unsupported 05/20/00 as non-fatal Ok(()).
    let inv_cmd = Failure { scsi_status: 0x02, sense_key: 0x05, asc: 0x20, ascq: 0x00, ..Default::default() };
    let mut fake_cap_inv = WriteAndCapFake {
        steps: VecDeque::from(vec![Step::BufCapErr(inv_cmd)]),
        ops: Vec::new(),
    };
    poll_buffer_capacity_after_first_write(&mut fake_cap_inv, &mut cap_buf, &cancel, &mut trace, Duration::from_secs(5))
        .expect("05/20/00 on post-LBA0 0x5C should be non-fatal");
    assert_eq!(fake_cap_inv.ops, vec![0x5C]);

    // 3d. Cancellation during post-LBA 0 0x5C sends SYNC CACHE immed and returns Cancelled.
    let cancelled = AtomicBool::new(true);
    let mut fake_cap_cancel = WriteAndCapFake {
        steps: VecDeque::new(),
        ops: Vec::new(),
    };
    let cancel_res = poll_buffer_capacity_after_first_write(&mut fake_cap_cancel, &mut cap_buf, &cancelled, &mut trace, Duration::from_secs(5));
    assert_eq!(cancel_res, Err(DaoBurnError::Cancelled));
    assert_eq!(fake_cap_cancel.ops, vec![0x35]);
}

#[test]
fn test_write_skips_opc_and_verify_by_default_truncates_max_sectors_and_rejects_imapi2() {
    let sim_default = BurnDebugOptions {
        test_write: true,
        max_sectors: Some(100_000),
        full_cdb_trace: true,
        force_opc_in_test_write: false,
    };
    // Even if caller requested verify=true and perform_opc=true, test_write forces verify=false and skips 0x54 OPC!
    assert_eq!(effective_opc_and_verify(true, true, &sim_default), (false, false));

    let sim_force_opc = BurnDebugOptions {
        force_opc_in_test_write: true,
        ..sim_default.clone()
    };
    assert_eq!(effective_opc_and_verify(true, false, &sim_force_opc), (false, true));
    assert_eq!(effective_opc_and_verify(true, true, &BurnDebugOptions::default()), (true, true));

    // RESERVE TRACK always reserves the full 16-sector-aligned ISO (>= 380,000 MMC-5 legal DAO
    // geometry), while WRITE(10) streaming truncates to `effective_write_sectors` and skips SYNC CACHE!
    assert_eq!(effective_reserve_sectors(2_295_104, &sim_default), 2_295_104);
    assert_eq!(effective_write_sectors(2_295_104, &sim_default), 100_000);
    assert!(should_skip_sync_cache_after_write(2_295_104, &sim_default));

    let sim_full = BurnDebugOptions {
        test_write: true,
        max_sectors: None,
        full_cdb_trace: true,
        force_opc_in_test_write: false,
    };
    assert_eq!(effective_reserve_sectors(2_295_104, &sim_full), 2_295_104);
    assert_eq!(effective_write_sectors(2_295_104, &sim_full), 2_295_104);
    assert!(!should_skip_sync_cache_after_write(2_295_104, &sim_full));

    assert_eq!(
        effective_write_sectors(2_295_104, &BurnDebugOptions { test_write: true, max_sectors: Some(0), ..Default::default() }),
        16
    );
    let sim_100 = BurnDebugOptions { test_write: true, max_sectors: Some(100), ..Default::default() };
    assert_eq!(effective_reserve_sectors(2_295_104, &sim_100), 2_295_104);
    assert_eq!(effective_write_sectors(2_295_104, &sim_100), 112);
    assert!(should_skip_sync_cache_after_write(2_295_104, &sim_100));
    assert_eq!(
        effective_write_sectors(2_295_104, &BurnDebugOptions { test_write: true, max_sectors: Some(9_000_000), ..Default::default() }),
        2_295_104
    );
    let real_with_max = BurnDebugOptions { test_write: false, max_sectors: Some(100), ..Default::default() };
    assert_eq!(effective_reserve_sectors(2_295_104, &real_with_max), 2_295_104);
    assert_eq!(effective_write_sectors(2_295_104, &real_with_max), 2_295_104);
    assert!(!should_skip_sync_cache_after_write(2_295_104, &real_with_max));

    // Simulated truncated write loop check (`max_sectors = 100` -> `reserve = 2,295,104`, `write = 112` -> 4 WRITE(10) chunks: 32+32+32+16).
    let reserve = effective_reserve_sectors(2_295_104, &sim_100);
    let write_sec = effective_write_sectors(2_295_104, &sim_100);
    assert_eq!(reserve, 2_295_104);
    assert_eq!(write_sec, 112);
    assert_eq!(mmc::reserve_track(reserve), [0x53, 0, 0, 0, 0, 0x00, 0x23, 0x05, 0x40, 0]);
    let mut issued_writes = Vec::new();
    let mut lba = 0u32;
    while lba < write_sec {
        let blocks = 32u32.min(write_sec - lba);
        issued_writes.push(mmc::write10(lba, blocks as u16));
        lba += blocks;
    }
    assert_eq!(issued_writes.len(), 4);
    assert_eq!(issued_writes[0], [0x2A, 0, 0, 0, 0, 0, 0, 0, 32, 0]);
    assert_eq!(issued_writes[3], [0x2A, 0, 0, 0, 0, 96, 0, 0, 16, 0]);

    // growisofs CLI arguments in Test Write mode include `dummy` and `noopc` by default.
    let gw_sim = build_growisofs_args_with_debug("G:", r"C:\iso\holo.iso", 8, true, true, DvdrWriteMode::Dao, &sim_default);
    assert!(gw_sim.contains(&"-use-the-force-luke=dummy".to_string()));
    assert!(gw_sim.contains(&"-use-the-force-luke=dao".to_string()));
    assert!(gw_sim.contains(&"-use-the-force-luke=noopc".to_string()));

    let gw_force_opc = build_growisofs_args_with_debug("G:", r"C:\iso\holo.iso", 8, false, true, DvdrWriteMode::Dao, &sim_force_opc);
    assert!(gw_force_opc.contains(&"-use-the-force-luke=dummy".to_string()));
    assert!(!gw_force_opc.contains(&"-use-the-force-luke=noopc".to_string()));

    // IMAPI2 must be rejected immediately in Test Write without touching any drive handle.
    let imapi_err = burn_with_debug(
        r"\\.\CdRom99",
        r"C:\nonexistent\holo.iso",
        8,
        true,
        true,
        DvdrWriteMode::Dao,
        WindowsBurnEngine::Imapi2,
        sim_default,
        Arc::new(AtomicBool::new(false)),
        |_, _| {},
    )
    .expect_err("IMAPI2 must be refused when test_write is enabled");
    assert!(imapi_err.contains("IMAPI2"), "got: {imapi_err}");
}

#[test]
fn format_cdb_trace_jsonl_captures_control_payload_omits_write_data_and_records_sense_and_win32() {
    let hdr_size = std::mem::size_of::<Sptd>() as u32;
    let full_ret = std::mem::size_of::<SptdSense>() as u32;

    // 1. Control DATA_OUT (`0x55 MODE SELECT` with Test Write `0x72`): payload captured up to 64B.
    let mut page05 = [0u8; 60];
    page05[8] = 0x05;
    page05[9] = 0x32;
    page05[10] = 0x72;
    page05[11] = 0x25;
    page05[12] = 0x08;
    page05[13] = 0x10;
    let line_55 = format_cdb_trace_jsonl(
        1,
        10_000_000,
        &CdbTraceCall {
            qpc_t0: 1_000_000,
            qpc_t1: 1_025_000,
            utc100ns: 134_095_000_000_000_000,
            cdb: &mmc::mode_select_10(60),
            dir: SCSI_IOCTL_DATA_OUT,
            req_len: 60,
            ioctl_ok: true,
            bytes_returned: hdr_size,
            scsi_status: 0x00,
            reported_xfer: 60,
            sense_info_len: 0,
            sense: &[0u8; 32],
            payload: Some(&page05),
            win32: 0,
        },
    );
    let v55: serde_json::Value = serde_json::from_str(&line_55).unwrap();
    assert_eq!(v55["seq"], 1);
    assert_eq!(v55["cdb_hex"], "55100000000000003C00");
    assert_eq!(v55["dir"], "out");
    assert_eq!(v55["req_len"], 60);
    assert_eq!(v55["xfer_len"], 60);
    assert_eq!(v55["elapsed_ms"], 2.5);
    assert_eq!(v55["scsi_status"], 0);
    assert!(v55["sense_hex"].is_null());
    assert_eq!(v55["win32"], 0);
    let p55 = v55["payload_hex"].as_str().unwrap();
    assert_eq!(p55.len(), 120);
    assert!(p55.starts_with("0000000000000000053272250810"));

    // 2. Bulk `0x2A WRITE(10)` DATA_OUT: payload_hex MUST be null even if slice passed.
    let dummy_iso = [0xAAu8; 64];
    let line_2a_ok = format_cdb_trace_jsonl(
        2,
        10_000_000,
        &CdbTraceCall {
            qpc_t0: 2_000_000,
            qpc_t1: 2_040_000,
            utc100ns: 134_095_000_001_000_000,
            cdb: &mmc::write10(66_784, 32),
            dir: SCSI_IOCTL_DATA_OUT,
            req_len: 65_536,
            ioctl_ok: true,
            bytes_returned: hdr_size,
            scsi_status: 0x00,
            reported_xfer: 65_536,
            sense_info_len: 0,
            sense: &[0u8; 32],
            payload: Some(&dummy_iso),
            win32: 0,
        },
    );
    let v2a: serde_json::Value = serde_json::from_str(&line_2a_ok).unwrap();
    assert_eq!(v2a["cdb_hex"], "2A00000104E000002000");
    assert!(v2a["payload_hex"].is_null());
    assert_eq!(v2a["xfer_len"], 65_536);

    // 3. `0x2A WRITE(10)` CHECK CONDITION `03/0C/00`: sense_hex captured cleanly.
    let mut sense_030c = [0u8; 32];
    sense_030c[0] = 0x70;
    sense_030c[2] = 0x03;
    sense_030c[7] = 0x0A;
    sense_030c[12] = 0x0C;
    sense_030c[13] = 0x00;
    let line_2a_err = format_cdb_trace_jsonl(
        3,
        10_000_000,
        &CdbTraceCall {
            qpc_t0: 3_000_000,
            qpc_t1: 1_814_070_000,
            utc100ns: 134_095_001_814_000_000,
            cdb: &mmc::write10(83_808, 32),
            dir: SCSI_IOCTL_DATA_OUT,
            req_len: 65_536,
            ioctl_ok: true,
            bytes_returned: full_ret,
            scsi_status: 0x02,
            reported_xfer: 0,
            sense_info_len: 18,
            sense: &sense_030c,
            payload: None,
            win32: 0,
        },
    );
    let verr: serde_json::Value = serde_json::from_str(&line_2a_err).unwrap();
    assert_eq!(verr["scsi_status"], 2);
    assert_eq!(verr["xfer_len"], 0);
    assert_eq!(verr["sense_hex"], "700003000000000A000000000C0000000000");
    assert_eq!(verr["win32"], 0);

    // 4. Win32 `ERROR_SEM_TIMEOUT (121)` (`ioctl_ok = false`): scsi_status, xfer_len, sense_hex are all null!
    let line_121 = format_cdb_trace_jsonl(
        4,
        10_000_000,
        &CdbTraceCall {
            qpc_t0: 4_000_000,
            qpc_t1: 6_004_000_000,
            utc100ns: 134_095_006_004_000_000,
            cdb: &mmc::write10(66_784, 32),
            dir: SCSI_IOCTL_DATA_OUT,
            req_len: 65_536,
            ioctl_ok: false,
            bytes_returned: 0,
            scsi_status: 0x00,
            reported_xfer: 0,
            sense_info_len: 32,
            sense: &sense_030c,
            payload: None,
            win32: ERROR_SEM_TIMEOUT,
        },
    );
    let v121: serde_json::Value = serde_json::from_str(&line_121).unwrap();
    assert!(v121["scsi_status"].is_null());
    assert!(v121["xfer_len"].is_null());
    assert!(v121["sense_hex"].is_null());
    assert_eq!(v121["win32"], 121);
}

#[test]
fn strict_finalize_and_opc_waits_abort_on_06_29_00_and_deferred_71_03_0c_00_and_dao_skips_0x5b() {
    use std::collections::VecDeque;

    assert_eq!(FINALIZE_TIMEOUT_S, 900);
    assert_eq!(TEST_WRITE_RELOAD_TIMEOUT_S, 45);

    enum Reply {
        OkNoData,
        OkData(Vec<u8>),
        Err(Failure),
    }

    struct StrictFake {
        replies: VecDeque<Reply>,
        cdbs: Vec<Vec<u8>>,
        timeouts: Vec<u32>,
    }

    impl StrictFake {
        fn new(replies: Vec<Reply>) -> Self {
            Self {
                replies: VecDeque::from(replies),
                cdbs: Vec::new(),
                timeouts: Vec::new(),
            }
        }
    }

    impl ScsiTransport for StrictFake {
        fn exec_once(&mut self, cdb: &[u8], data: Option<&mut [u8]>, timeout_s: u32) -> Result<(), Failure> {
            self.cdbs.push(cdb.to_vec());
            self.timeouts.push(timeout_s);
            match self.replies.pop_front().expect("unexpected exec_once") {
                Reply::OkNoData => Ok(()),
                Reply::OkData(bytes) => {
                    let out = data.expect("expected data buffer");
                    let n = bytes.len().min(out.len());
                    out[..n].copy_from_slice(&bytes[..n]);
                    Ok(())
                }
                Reply::Err(f) => Err(f),
            }
        }

        fn exec_write_once(&mut self, _cdb: &[u8], _data: &mut [u8], _timeout_s: u32) -> Result<u32, Failure> {
            panic!("unexpected exec_write_once");
        }

        fn sync_cache_immed(&mut self) {
            self.cdbs.push(mmc::sync_cache(true).to_vec());
        }
    }

    let hdr_only = std::mem::size_of::<Sptd>() as u32;
    let full_ret = std::mem::size_of::<SptdSense>() as u32;
    let cancel = AtomicBool::new(false);

    // 1. Mid-Lead-Out USB bus reset `06/29/00` after `0x35 02` -> MUST return TransportAbort (never swallowed to Ok)!
    let ua_reset = Failure {
        scsi_status: 0x02,
        sense_key: UNIT_ATTENTION,
        asc: 0x29,
        ascq: 0x00,
        ..Default::default()
    };
    let busy_progress = Failure {
        scsi_status: 0x02,
        sense_key: 0x02,
        asc: 0x04,
        ascq: 0x08,
        sksv_progress: Some(32_768),
        ..Default::default()
    };
    let mut fake_sync_ua = StrictFake::new(vec![
        Reply::OkNoData,
        Reply::Err(busy_progress),
        Reply::Err(ua_reset),
        Reply::OkNoData, // must NEVER be reached!
    ]);
    let res_ua = run_sync_cache_finalize(&mut fake_sync_ua, &cancel, Duration::ZERO, &|_, _| {});
    assert!(matches!(res_ua, Err(DaoBurnError::TransportAbort(_))), "got: {res_ua:?}");
    assert_eq!(fake_sync_ua.cdbs.len(), 3);
    assert_eq!(fake_sync_ua.cdbs[0][0], 0x35);
    assert_eq!(fake_sync_ua.cdbs[1][0], 0x00);
    assert_eq!(fake_sync_ua.cdbs[2][0], 0x00);

    // 2. Deferred Lead-Out Write Error `71 00 03 ... 0C 00` during `0x35 02` TUR poll -> MUST return Failed!
    let mut raw_71_030c = [0u8; 32];
    raw_71_030c[0] = 0x71;
    raw_71_030c[2] = 0x03;
    raw_71_030c[7] = 0x0A;
    raw_71_030c[12] = 0x0C;
    raw_71_030c[13] = 0x00;
    let deferred_030c = evaluate_sptd_outcome(
        &TEST_UNIT_READY,
        SCSI_IOCTL_DATA_UNSPECIFIED,
        0,
        full_ret,
        0x02,
        0,
        20,
        &raw_71_030c,
    )
    .expect_err("deferred 0x71 03/0C/00 must parse as Failure");
    let mut fake_sync_030c = StrictFake::new(vec![
        Reply::OkNoData,
        Reply::Err(busy_progress),
        Reply::Err(deferred_030c),
        Reply::OkNoData, // must NEVER be reached!
    ]);
    let res_030c = run_sync_cache_finalize(&mut fake_sync_030c, &cancel, Duration::ZERO, &|_, _| {});
    match res_030c {
        Err(DaoBurnError::Failed(msg)) => assert!(msg.contains("03/0C/00"), "got: {msg}"),
        other => panic!("expected DaoBurnError::Failed with 03/0C/00, got: {other:?}"),
    }
    assert_eq!(fake_sync_030c.cdbs.len(), 3);

    // 3. Synchronous `0x35 00` fallback uses full 900s FINALIZE_TIMEOUT_S budget.
    let inv_field = Failure { scsi_status: 0x02, sense_key: 0x05, asc: 0x24, ascq: 0x00, ..Default::default() };
    let mut fake_sync_900 = StrictFake::new(vec![Reply::Err(inv_field), Reply::OkNoData]);
    run_sync_cache_finalize(&mut fake_sync_900, &cancel, Duration::ZERO, &|_, _| {})
        .expect("synchronous 0x35 00 fallback should succeed");
    assert_eq!(fake_sync_900.cdbs[0], mmc::sync_cache(true));
    assert_eq!(fake_sync_900.cdbs[1], mmc::sync_cache(false));
    assert_eq!(fake_sync_900.timeouts[1], 900);

    // 4a. Synchronous `0x54 SEND OPC` returning `Ok` completes with ZERO extra `0x00 TUR`!
    let mut trace = BurnTrace { file: None, started: Instant::now() };
    let mut fake_opc_sync = StrictFake::new(vec![Reply::OkNoData]);
    let opc_sync_res = run_opc(&mut fake_opc_sync, &cancel, &mut trace, &|_, _| {});
    assert!(matches!(opc_sync_res, Ok(OpcOutcome::Done { .. })), "got: {opc_sync_res:?}");
    assert_eq!(fake_opc_sync.cdbs, vec![mmc::send_opc(true).to_vec()]);

    // 4b. `SEND OPC (0x54)` returning `02/04/07` polls `TUR` and aborts with TransportAbort on descriptor `72 06 29 00`.
    let desc_ua = evaluate_sptd_outcome(
        &TEST_UNIT_READY,
        SCSI_IOCTL_DATA_UNSPECIFIED,
        0,
        hdr_only + 8,
        0x02,
        0,
        8,
        &[0x72, 0x06, 0x29, 0x00, 0, 0, 0, 0],
    )
    .unwrap_err();
    let opc_in_progress = Failure {
        scsi_status: 0x02,
        sense_key: 0x02,
        asc: 0x04,
        ascq: 0x07,
        ..Default::default()
    };
    let mut fake_opc_ua = StrictFake::new(vec![Reply::Err(opc_in_progress), Reply::Err(desc_ua)]);
    let opc_res = run_opc(&mut fake_opc_ua, &cancel, &mut trace, &|_, _| {});
    assert!(matches!(opc_res, Err(DaoBurnError::TransportAbort(_))), "got: {opc_res:?}");
    assert_eq!(fake_opc_ua.cdbs, vec![mmc::send_opc(true).to_vec(), TEST_UNIT_READY.to_vec()]);

    // 5. `DvdrWriteMode::Dao` NEVER sends `0x5B CLOSE TRACK/SESSION` or post-sync `0x51`!
    let mut fake_dao_close = StrictFake::new(vec![]);
    finalize_post_sync_close(&mut fake_dao_close, DvdrWriteMode::Dao, &cancel, Duration::ZERO, &|_, _| {})
        .expect("DAO post-sync close must be a no-op");
    assert!(fake_dao_close.cdbs.is_empty(), "DAO must issue 0 0x5B/0x51 CDBs");

    // 6. `DvdrWriteMode::Incremental` sends `0x5B` and aborts if post-track `0x51` hits Win32 121 (never swallowed!).
    let mut disc_complete = vec![0u8; 34];
    disc_complete[2] = 0x0E; // disc_status = 2 (Complete)
    let mut fake_inc_ok = StrictFake::new(vec![
        Reply::OkNoData,              // 0x5B close_track(1)
        Reply::OkNoData,              // TUR ready
        Reply::OkData(disc_complete), // 0x51 -> Complete (2), so session/finalize skipped
    ]);
    finalize_post_sync_close(&mut fake_inc_ok, DvdrWriteMode::Incremental, &cancel, Duration::ZERO, &|_, _| {})
        .expect("Incremental close_track + complete disc_status should succeed");
    assert_eq!(fake_inc_ok.cdbs[0][0], 0x5B);
    assert_eq!(fake_inc_ok.cdbs[1][0], 0x00);
    assert_eq!(fake_inc_ok.cdbs[2][0], 0x51);

    let mut fake_inc_121 = StrictFake::new(vec![
        Reply::OkNoData, // 0x5B close_track(1)
        Reply::OkNoData, // TUR ready
        Reply::Err(Failure { win32: Some(ERROR_SEM_TIMEOUT), ..Default::default() }), // 0x51 Win32 121
    ]);
    let inc_121_res =
        finalize_post_sync_close(&mut fake_inc_121, DvdrWriteMode::Incremental, &cancel, Duration::ZERO, &|_, _| {});
    assert!(matches!(inc_121_res, Err(DaoBurnError::TransportAbort(_))), "got: {inc_121_res:?}");
}

#[test]
fn post_test_write_reload_verifies_blank_tolerates_06_28_00_rejects_06_29_00_and_runs_on_non_transport_errors() {
    use std::collections::VecDeque;

    // P1-4 policy: reload runs on Ok, Cancelled, Failed, Unsupported when test_write=true; skipped ONLY on TransportAbort!
    assert!(should_reload_tray_after_test_write(true, &Ok::<(), DaoBurnError>(())));
    assert!(should_reload_tray_after_test_write(true, &Err::<(), DaoBurnError>(DaoBurnError::Cancelled)));
    assert!(should_reload_tray_after_test_write(true, &Err::<(), DaoBurnError>(DaoBurnError::Failed("03/0C/00".into()))));
    assert!(should_reload_tray_after_test_write(true, &Err::<(), DaoBurnError>(DaoBurnError::Unsupported)));
    assert!(!should_reload_tray_after_test_write(
        true,
        &Err::<(), DaoBurnError>(DaoBurnError::TransportAbort("win32=121".into()))
    ));
    assert!(!should_reload_tray_after_test_write(false, &Ok::<(), DaoBurnError>(())));

    // growisofs stderr TransportAbort classifier distinguishes Win32 121 / SK=6h from 03/0C/00 Medium Error.
    assert!(is_growisofs_transport_abort(":-( unable to WRITE@LBA=104e0h: 信号灯超时时间已到。 (win32=121)"));
    assert!(is_growisofs_transport_abort("FATAL: SK=6h/ASC=29h/ASCQ=00h"));
    assert!(!is_growisofs_transport_abort(":-( unable to WRITE@LBA=340h: SK=3h/ASC=0Ch/ASCQ=00h"));

    enum Step {
        OkNoData,
        OkData(Vec<u8>),
        Err(Failure),
    }

    struct ReloadFake(VecDeque<Step>);
    impl ScsiTransport for ReloadFake {
        fn exec_once(&mut self, _cdb: &[u8], data: Option<&mut [u8]>, _timeout_s: u32) -> Result<(), Failure> {
            match self.0.pop_front().expect("unexpected exec_once") {
                Step::OkNoData => Ok(()),
                Step::OkData(b) => {
                    let out = data.expect("data buffer");
                    let n = b.len().min(out.len());
                    out[..n].copy_from_slice(&b[..n]);
                    Ok(())
                }
                Step::Err(f) => Err(f),
            }
        }
        fn exec_write_once(&mut self, _cdb: &[u8], _data: &mut [u8], _timeout_s: u32) -> Result<u32, Failure> {
            panic!("unexpected write")
        }
        fn sync_cache_immed(&mut self) {}
    }

    // 1. Spin-up sequence: 02/3A/00 -> 02/04/01 -> 06/28/00 -> TUR Ok -> 0x46 (0x0011) -> 0x51 (disc_status=0) => verified_blank = true!
    let mut prof_dvdr = vec![0u8; 8];
    prof_dvdr[6] = 0x00;
    prof_dvdr[7] = 0x11;
    let mut disc_blank = vec![0u8; 34];
    disc_blank[2] = 0x00; // disc_status = 0 (Blank)
    let mut fake_ok = ReloadFake(VecDeque::from(vec![
        Step::Err(Failure { scsi_status: 0x02, sense_key: 0x02, asc: 0x3A, ascq: 0x00, ..Default::default() }),
        Step::Err(Failure { scsi_status: 0x02, sense_key: 0x02, asc: 0x04, ascq: 0x01, ..Default::default() }),
        Step::Err(Failure { scsi_status: 0x02, sense_key: UNIT_ATTENTION, asc: 0x28, ascq: 0x00, ..Default::default() }),
        Step::OkNoData,
        Step::OkData(prof_dvdr.clone()),
        Step::OkData(disc_blank),
    ]));
    assert_eq!(
        wait_and_verify_post_reload_disc(&mut fake_ok, Duration::from_secs(5), Duration::ZERO),
        (true, Some(0x0011), Some(0))
    );

    // 2. Non-blank `disc_status = 2` -> verified_blank MUST be false!
    let mut disc_written = vec![0u8; 34];
    disc_written[2] = 0x0E; // disc_status = 2
    let mut fake_written = ReloadFake(VecDeque::from(vec![
        Step::OkNoData,
        Step::OkData(prof_dvdr),
        Step::OkData(disc_written),
    ]));
    assert_eq!(
        wait_and_verify_post_reload_disc(&mut fake_written, Duration::from_secs(5), Duration::ZERO),
        (false, Some(0x0011), Some(2))
    );

    // 3. `06/29/00` (bus reset) during reload TUR -> MUST NOT be swallowed, aborts with verified_blank = false!
    let mut fake_reset = ReloadFake(VecDeque::from(vec![Step::Err(Failure {
        scsi_status: 0x02,
        sense_key: UNIT_ATTENTION,
        asc: 0x29,
        ascq: 0x00,
        ..Default::default()
    })]));
    assert_eq!(
        wait_and_verify_post_reload_disc(&mut fake_reset, Duration::from_secs(5), Duration::ZERO),
        (false, None, None)
    );
}

#[test]
fn growisofs_tray_unlock_policy_matches_error_kind() {
    assert!(should_unlock_tray_after_growisofs(
        false,
        &Err::<(), _>(DaoBurnError::Failed("03/0C/00".into()))
    ));
    assert!(should_unlock_tray_after_growisofs(
        false,
        &Err::<(), _>(DaoBurnError::Cancelled)
    ));
    assert!(should_unlock_tray_after_growisofs(
        false,
        &Err::<(), _>(DaoBurnError::Unsupported)
    ));
    assert!(!should_unlock_tray_after_growisofs(
        false,
        &Err::<(), _>(DaoBurnError::TransportAbort("win32=121".into()))
    ));
    assert!(!should_unlock_tray_after_growisofs(false, &Ok::<(), _>(())));
    assert!(!should_unlock_tray_after_growisofs(
        true,
        &Err::<(), _>(DaoBurnError::Failed("03/0C/00".into()))
    ));
}
