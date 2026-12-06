param(
    [string]$OutPath = ""
)

$ErrorActionPreference = "Stop"

$RepoRoot = Split-Path -Parent $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($OutPath)) {
    $OutPath = Join-Path $RepoRoot "src-tauri\binaries\growisofs-x86_64-pc-windows-msvc.exe"
} elseif (-not [System.IO.Path]::IsPathRooted($OutPath)) {
    $OutPath = Join-Path $RepoRoot $OutPath
}

$SrcDir = Join-Path $RepoRoot "third_party\dvd+rw-tools"
if (-not (Test-Path (Join-Path $SrcDir "growisofs.c"))) {
    throw "Missing vendored source under $SrcDir"
}

function Find-MingwBinDir {
    $candidates = @(
        "D:\msys2\ucrt64\bin",
        "D:\msys2\mingw64\bin",
        "C:\msys64\ucrt64\bin",
        "C:\msys64\mingw64\bin",
        "C:\ProgramData\mingw64\mingw64\bin",
        "C:\mingw64\bin"
    )
    foreach ($dir in $candidates) {
        if ((Test-Path (Join-Path $dir "gcc.exe")) -and (Test-Path (Join-Path $dir "g++.exe"))) {
            return $dir
        }
    }
    $pathGcc = Get-Command gcc.exe -ErrorAction SilentlyContinue
    if ($pathGcc -and ($pathGcc.Source -notmatch '(?i)strawberry')) {
        $dir = Split-Path -Parent $pathGcc.Source
        if ((Test-Path (Join-Path $dir "g++.exe"))) {
            return $dir
        }
    }
    throw "MinGW-w64 toolchain (gcc.exe + g++.exe) not found in standard directories or PATH."
}

$BinDir = Find-MingwBinDir
$Gcc = Join-Path $BinDir "gcc.exe"
$Gxx = Join-Path $BinDir "g++.exe"
$Windres = Join-Path $BinDir "windres.exe"
$Objdump = Join-Path $BinDir "objdump.exe"
if (-not (Test-Path $Objdump)) {
    $cmdObjdump = Get-Command objdump.exe -ErrorAction SilentlyContinue
    if ($cmdObjdump) { $Objdump = $cmdObjdump.Source } else { $Objdump = "" }
}

$env:PATH = "$BinDir;$env:PATH"

$OutDir = Split-Path -Parent $OutPath
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

$TempBuildDir = Join-Path ([System.IO.Path]::GetTempPath()) ("discratcher-growisofs-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $TempBuildDir | Out-Null

try {
    $objs = @()

    if (Test-Path $Windres) {
        $rcObj = Join-Path $TempBuildDir "growisofs_rc.o"
        & $Windres "-I" $SrcDir (Join-Path $SrcDir "growisofs.rc") "-O" "coff" "-o" $rcObj
        if ($LASTEXITCODE -ne 0) { throw "windres failed with exit code $LASTEXITCODE" }
        $objs += $rcObj
    }

    $cObj = Join-Path $TempBuildDir "growisofs.o"
    & $Gcc -O2 -Wformat=2 -Werror=format-security -D_WIN32 -D_WIN32_WINNT=0x0600 "-I$SrcDir" -c (Join-Path $SrcDir "growisofs.c") -o $cObj
    if ($LASTEXITCODE -ne 0) { throw "gcc failed compiling growisofs.c ($LASTEXITCODE)" }
    $objs += $cObj

    $cppObj = Join-Path $TempBuildDir "growisofs_mmc.o"
    & $Gxx -O2 -fno-exceptions -fpermissive -Wformat=2 -Werror=format-security -D_WIN32 -D_WIN32_WINNT=0x0600 "-I$SrcDir" -c (Join-Path $SrcDir "growisofs_mmc.cpp") -o $cppObj
    if ($LASTEXITCODE -ne 0) { throw "g++ failed compiling growisofs_mmc.cpp ($LASTEXITCODE)" }
    $objs += $cppObj

    $linkArgs = @("-O2", "-fno-exceptions", "-static", "-static-libgcc", "-static-libstdc++", "-o", $OutPath) + $objs + @("-lcfgmgr32")
    & $Gxx @linkArgs
    if ($LASTEXITCODE -ne 0) { throw "g++ failed linking $OutPath ($LASTEXITCODE)" }

    $verOut = & $OutPath -version 2>&1 | Out-String
    if ($LASTEXITCODE -ne 0) {
        throw "Smoke test '$OutPath -version' failed ($LASTEXITCODE): $verOut"
    }
    if ($verOut -notmatch "growisofs") {
        throw "Unexpected -version output from ${OutPath}: $verOut"
    }
    Write-Host "Built growisofs successfully: $OutPath"
    Write-Host ($verOut.Trim())

    if ($Objdump -and (Test-Path $Objdump)) {
        $imports = & $Objdump -p $OutPath | Select-String -Pattern "DLL Name:"
        $dlls = $imports | ForEach-Object { ($_ -replace '.*DLL Name:\s*', '').Trim() }
        Write-Host ("Imported DLLs: " + ($dlls -join ", "))
        $forbidden = $dlls | Where-Object { $_ -match '(?i)(libgcc|libstdc\+\+|libwinpthread|msys-|cygwin)' }
        if ($forbidden) {
            throw ("Non-static runtime DLL dependency detected: " + ($forbidden -join ", "))
        }
    }
}
finally {
    if (Test-Path $TempBuildDir) {
        Remove-Item -Recurse -Force $TempBuildDir -ErrorAction SilentlyContinue
    }
}
