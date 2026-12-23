$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '..')
try {
    Write-Output "`n  U L T R O N    /    Source installer`n"
    Write-Output '  Building and installing the optimized Rust binary with Cargo...'
    cargo install --locked --path crates/tui
    if ($LASTEXITCODE -ne 0) { throw "Installation failed" }
    Write-Output "`n  Ready. Run ultron config to set up models and accounts.`n"
} finally {
    Pop-Location
}
