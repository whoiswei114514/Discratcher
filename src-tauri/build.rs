fn main() {
    #[cfg(target_os = "windows")]
    ensure_windows_growisofs_sidecar();

    tauri_build::build()
}

#[cfg(target_os = "windows")]
fn ensure_windows_growisofs_sidecar() {
    use std::path::Path;
    use std::process::Command;

    let sources = [
        "../scripts/build-growisofs-win.ps1",
        "../third_party/dvd+rw-tools/growisofs.c",
        "../third_party/dvd+rw-tools/growisofs_mmc.cpp",
        "../third_party/dvd+rw-tools/transport.hxx",
        "../third_party/dvd+rw-tools/mp.h",
        "../third_party/dvd+rw-tools/win32err.h",
        "../third_party/dvd+rw-tools/asctable.h",
        "../third_party/dvd+rw-tools/growisofs.manifest",
        "../third_party/dvd+rw-tools/growisofs.rc",
    ];
    for s in &sources {
        println!("cargo:rerun-if-changed={s}");
    }

    let sidecar = Path::new("binaries/growisofs-x86_64-pc-windows-msvc.exe");
    let sidecar_mtime = std::fs::metadata(sidecar).and_then(|m| m.modified()).ok();
    let needs_build = match sidecar_mtime {
        None => true,
        Some(bin_t) => sources.iter().any(|s| {
            std::fs::metadata(s)
                .and_then(|m| m.modified())
                .map(|src_t| src_t > bin_t)
                .unwrap_or(false)
        }),
    };

    if needs_build {
        let status = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
                "../scripts/build-growisofs-win.ps1",
            ])
            .status()
            .expect("failed to launch powershell.exe to build growisofs sidecar");
        assert!(status.success(), "scripts/build-growisofs-win.ps1 failed with {status}");
    }
}
