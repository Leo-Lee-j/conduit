# Shared local, CI, and release verification for the core test suite.
$ErrorActionPreference = 'Stop'

function Invoke-Check([string]$Program, [string[]]$Arguments) {
    Write-Host "> $Program $($Arguments -join ' ')"
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "$Program failed with exit code $LASTEXITCODE."
    }
}

Push-Location (Join-Path $PSScriptRoot '..')
try {
    Invoke-Check python @('scripts/check-gpui-vendor.py')
    Invoke-Check python @('scripts/check-i18n.py')
    Invoke-Check python @('scripts/test-release-notes.py')
    Invoke-Check python @('scripts/test-release-publication.py')
    Invoke-Check node @('--test', 'web/remote/app.test.cjs')
    Invoke-Check cargo @('fmt', '--all', '--check')
    Invoke-Check cargo @('clippy', '--locked', '-p', 'pet-core', '--all-targets', '--', '-D', 'warnings')
    Invoke-Check cargo @('test', '--locked', '-p', 'pet-core')
    Invoke-Check cargo @('clippy', '--locked', '--all-targets', '--features', 'ui-tests', '--', '-D', 'warnings')
    # ui-tests includes the ordinary tests, so run the combined suite once.
    Invoke-Check cargo @('test', '--locked', '--features', 'ui-tests', '--', '--test-threads=1')
    # Also compile the shipping binaries without test-only features.
    Invoke-Check cargo @('build', '--locked', '--bin', 'conduit', '--bin', 'conduit-updater', '--bin', 'conduit-launcher')
}
finally {
    Pop-Location
}
