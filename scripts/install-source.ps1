$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '..')
try {
    cargo install --locked --path crates/tui
    if ($LASTEXITCODE -ne 0) { throw "Installation failed" }
} finally {
    Pop-Location
}
