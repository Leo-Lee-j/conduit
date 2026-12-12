# Install the pinned Windows x64 runner without compiling it from source.
param(
    [string]$InstallDirectory = (Join-Path ([IO.Path]::GetTempPath()) 'conduit-ci-tools-nextest-0.9.152')
)

$ErrorActionPreference = 'Stop'
$version = '0.9.152'
$sha256 = 'cc6bf4b6a7ac18e462cd6c9bae67e26921b888249c2988c6acabf3df387ed9d6'
$url = "https://github.com/nextest-rs/nextest/releases/download/cargo-nextest-$version/cargo-nextest-$version-x86_64-pc-windows-msvc.zip"
New-Item -ItemType Directory -Path $InstallDirectory -Force | Out-Null
$archive = Join-Path $InstallDirectory 'cargo-nextest.zip'
if (!(Test-Path -LiteralPath $archive)) {
    Invoke-WebRequest -Uri $url -OutFile $archive
}
if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant() -ne $sha256) {
    throw "Nextest archive checksum mismatch: $archive"
}
$executable = Join-Path $InstallDirectory 'cargo-nextest.exe'
$zip = [IO.Compression.ZipFile]::OpenRead($archive)
try {
    $entry = $zip.GetEntry('cargo-nextest.exe')
    if (!$entry) { throw 'Nextest executable is missing from the verified archive.' }
    $stream = $entry.Open()
    try {
        $expected = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($stream))
    }
    finally { $stream.Dispose() }
    # Repeated installation must not overwrite an identical executable that
    # another local verification is currently running (Windows locks it).
    if (!(Test-Path -LiteralPath $executable) -or
        (Get-FileHash -LiteralPath $executable -Algorithm SHA256).Hash -ne $expected) {
        [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $executable, $true)
    }
}
finally { $zip.Dispose() }
$env:PATH = "$InstallDirectory;$env:PATH"
if ($env:GITHUB_PATH) {
    $InstallDirectory >> $env:GITHUB_PATH
}
& $executable nextest --version
if ($LASTEXITCODE -ne 0) {
    throw 'Nextest installation failed.'
}
