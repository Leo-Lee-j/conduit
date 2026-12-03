param(
    [switch]$SkipBuild,
    [string]$MakeNsis,
    [string]$RuntimeDir
)

$ErrorActionPreference = 'Stop'
$taskRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
if (-not $MakeNsis) {
    $taskCompiler = Get-Command makensis.exe -CommandType Application -ErrorAction SilentlyContinue
    $taskCandidates = @(
        if ($taskCompiler) { $taskCompiler.Source }
        foreach ($taskDirectory in @(${env:ProgramFiles(x86)}, $env:ProgramFiles)) {
            if ($taskDirectory) { Join-Path $taskDirectory 'NSIS\makensis.exe' }
        }
        if ($env:LOCALAPPDATA) { Join-Path $env:LOCALAPPDATA 'tauri\NSIS\makensis.exe' }
    )
    $MakeNsis = $taskCandidates | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -First 1
}
if (-not $MakeNsis -or -not (Test-Path -LiteralPath $MakeNsis -PathType Leaf)) {
    throw "NSIS 3 is required. Install NSIS and pass -MakeNsis <path to makensis.exe>. Compiler not found: '$MakeNsis'."
}
$MakeNsis = (Resolve-Path -LiteralPath $MakeNsis).Path
$taskNsisVersion = & $MakeNsis /VERSION
if ($LASTEXITCODE -ne 0 -or "$taskNsisVersion" -notmatch '^v?3\.') {
    throw "NSIS 3 is required. Compiler '$MakeNsis' reported: $taskNsisVersion"
}
Write-Host "NSIS compiler: $MakeNsis ($taskNsisVersion)"
Push-Location $taskRoot
try {
    $taskVersionMatch = Get-Content -LiteralPath (Join-Path $taskRoot 'Cargo.toml') |
        Select-String '^version\s*=\s*"([^"]+)"' | Select-Object -First 1
    if (-not $taskVersionMatch) { throw 'Cannot read package version from Cargo.toml.' }
    $taskVersion = $taskVersionMatch.Matches.Groups[1].Value
    if ($taskVersion -cnotmatch '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-beta\.[1-9][0-9]*)?\z') {
        throw 'Package version must be X.Y.Z or X.Y.Z-beta.N (N must be positive, without leading zeros or build metadata).'
    }
    # Match build.rs: Windows numeric resources use X.Y.Z.0, while all visible
    # versions, filenames and update identities retain the complete SemVer.
    $taskBaseVersion = $taskVersion.Split('-')[0]
    foreach ($taskPart in $taskBaseVersion.Split('.')) {
        if ([System.Numerics.BigInteger]::Parse($taskPart) -gt 65535) {
            throw 'Windows version components must fit in 16 bits (0..65535).'
        }
    }
    $taskNumericVersion = "$taskBaseVersion.0"
    if (-not $SkipBuild) {
        & cargo build --release --locked --bin conduit --bin conduit-updater --bin conduit-launcher
        if ($LASTEXITCODE -ne 0) { throw 'Release build failed.' }
    }
    $taskExe = Join-Path $taskRoot 'target\release\conduit.exe'
    $taskUpdater = Join-Path $taskRoot 'target\release\conduit-updater.exe'
    $taskLauncher = Join-Path $taskRoot 'target\release\conduit-launcher.exe'
    if (-not (Test-Path -LiteralPath $taskLauncher)) { throw "Missing launcher: $taskLauncher" }
    if (-not (Test-Path -LiteralPath $taskUpdater)) { throw "Missing update helper: $taskUpdater" }
    if (-not (Test-Path -LiteralPath $taskExe)) { throw "Missing release executable: $taskExe" }
    $taskImage = [IO.File]::ReadAllBytes($taskExe)
    $taskPeOffset = [BitConverter]::ToInt32($taskImage, 0x3c)
    if ([BitConverter]::ToUInt16($taskImage, $taskPeOffset + 4) -ne 0x8664) {
        throw 'This installer requires an x64 executable.'
    }
    foreach ($taskBinary in @($taskExe, $taskLauncher)) {
        if ([Diagnostics.FileVersionInfo]::GetVersionInfo($taskBinary).ProductVersion -cne $taskVersion) {
            throw "Executable version does not match Cargo.toml; rebuild before packaging: $taskBinary"
        }
    }
    if (-not $RuntimeDir) {
        $taskVsWhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
        if (Test-Path -LiteralPath $taskVsWhere) {
            $taskVsRoot = & $taskVsWhere -latest -products '*' -property installationPath
            if ($taskVsRoot) {
                $taskRedist = Join-Path $taskVsRoot 'VC\Redist\MSVC'
                $taskCrt = Get-ChildItem -LiteralPath $taskRedist -Directory -ErrorAction SilentlyContinue |
                    Sort-Object Name -Descending | ForEach-Object {
                        Join-Path $_.FullName 'x64\Microsoft.VC143.CRT'
                    } | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
                if ($taskCrt) { $RuntimeDir = $taskCrt }
            }
        }
    }
    if (-not $RuntimeDir) {
        throw 'Cannot locate Microsoft x64 CRT redistributable DLLs. Pass -RuntimeDir <Microsoft.VC143.CRT directory>.'
    }
    $taskDist = Join-Path $taskRoot 'target\dist'
    $null = New-Item -ItemType Directory -Force -Path $taskDist
    $taskOutput = Join-Path $taskDist "Conduit-$taskVersion-windows-x64-setup.exe"
    $taskArguments = @(
        '/V3', '/INPUTCHARSET', 'UTF8',
        "/DAPP_VERSION=$taskVersion",
        "/DAPP_NUMERIC_VERSION=$taskNumericVersion",
        "/DAPP_EXE=$taskExe",
        "/DUPDATER_EXE=$taskUpdater",
        "/DLAUNCHER_EXE=$taskLauncher",
        "/DAPP_ICON=$(Join-Path $taskRoot 'assets\app-icons\icon.ico')",
        "/DAPP_LICENSE=$(Join-Path $taskRoot 'LICENSE')",
        "/DAPP_NOTICE=$(Join-Path $taskRoot 'NOTICE')",
        "/DOUTPUT_FILE=$taskOutput"
    )
    if ($RuntimeDir) {
        $RuntimeDir = (Resolve-Path -LiteralPath $RuntimeDir).Path
        $taskDlls = @(Get-ChildItem -LiteralPath $RuntimeDir -Filter '*.dll' -File)
        if (-not $taskDlls.Count) { throw 'RuntimeDir contains no DLL files.' }
        $taskUninstall = Join-Path $taskDist 'runtime-uninstall.nsh'
        $taskDlls | ForEach-Object { 'Delete "$INSTDIR\' + $_.Name + '"' } |
            Set-Content -LiteralPath $taskUninstall -Encoding utf8
        $taskArguments += "/DRUNTIME_DIR=$RuntimeDir"
        $taskArguments += "/DRUNTIME_UNINSTALL=$taskUninstall"
    }
    & $MakeNsis @taskArguments (Join-Path $PSScriptRoot 'windows\installer.nsi')
    if ($LASTEXITCODE -ne 0) { throw 'NSIS packaging failed.' }
    $taskHash = (Get-FileHash -LiteralPath $taskOutput -Algorithm SHA256).Hash.ToLowerInvariant()
    "$taskHash  $([IO.Path]::GetFileName($taskOutput))" |
        Set-Content -LiteralPath "$taskOutput.sha256" -Encoding ascii
    Write-Output "Installer: $taskOutput"
    Write-Output "SHA256: $taskHash"
} finally {
    Pop-Location
}
