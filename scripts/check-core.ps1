# Shared local, CI, and release verification for the core test suite.
param(
    [ValidateSet('All', 'Verify', 'Build')]
    [string]$Stage = 'All',
    [ValidateSet('Cargo', 'Nextest')]
    [string]$TestRunner = 'Cargo'
)

$ErrorActionPreference = 'Stop'

function Invoke-Check([string]$Program, [string[]]$Arguments) {
    Write-Host "> $Program $($Arguments -join ' ')"
    $timer = [Diagnostics.Stopwatch]::StartNew()
    try {
        & $Program @Arguments
        if ($LASTEXITCODE -ne 0) {
            throw "$Program failed with exit code $LASTEXITCODE."
        }
    }
    finally {
        $timer.Stop()
        $duration = '{0:N1}s' -f $timer.Elapsed.TotalSeconds
        Write-Host "Completed in $duration"
        if ($env:GITHUB_STEP_SUMMARY) {
            "- ``$Program $($Arguments -join ' ')``: $duration" >> $env:GITHUB_STEP_SUMMARY
        }
    }
}

Push-Location (Join-Path $PSScriptRoot '..')
try {
    if ($Stage -in @('All', 'Verify')) {
        Invoke-Check python @('scripts/check-gpui-vendor.py')
        Invoke-Check python @('scripts/check-i18n.py')
        Invoke-Check python @('scripts/test-ci.py')
        Invoke-Check python @('scripts/test-release-notes.py')
        Invoke-Check python @('scripts/test-release-publication.py')
        Invoke-Check node @('--test', 'web/remote/app.test.cjs')
        Invoke-Check cargo @('fmt', '--all', '--check')
        Invoke-Check cargo @('clippy', '--locked', '-p', 'pet-core', '--all-targets', '--', '-D', 'warnings')
        Invoke-Check cargo @('test', '--locked', '-p', 'pet-core')
        Invoke-Check cargo @('clippy', '--locked', '--all-targets', '--features', 'ui-tests', '--', '-D', 'warnings')
        # ui-tests includes the ordinary tests, so run the combined suite once.
        if ($TestRunner -eq 'Nextest') {
            Invoke-Check cargo @('nextest', 'run', '--locked', '--features', 'ui-tests', '--timings', '--profile', 'ci')
            # Nextest runs unit/integration tests but does not run doctests.
            Invoke-Check cargo @('test', '--doc', '--locked', '--features', 'ui-tests')
        }
        else {
            Invoke-Check cargo @('test', '--locked', '--features', 'ui-tests', '--timings', '--', '--test-threads=1')
        }
    }
    # Also compile the shipping binaries without test-only features.
    if ($Stage -in @('All', 'Build')) {
        Invoke-Check cargo @('build', '--locked', '--timings', '--bin', 'conduit', '--bin', 'conduit-updater', '--bin', 'conduit-launcher')
    }
}
finally {
    Pop-Location
}
