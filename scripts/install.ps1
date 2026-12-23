# Install from GitHub Releases using Windows PowerShell or PowerShell 7.
& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    $color = !$env:NO_COLOR -and $env:TERM -ne 'dumb' -and ![Console]::IsOutputRedirected
    function Write-UltronLine([string]$Label, [string]$Detail = '') {
        if ($color) {
            Write-Host $Label -ForegroundColor Cyan -NoNewline
            Write-Host $Detail
        } else {
            Write-Output "$Label$Detail"
        }
    }
    $logo = @'

   _   _ _   _____ ____   ___  _   _
  | | | | | |_   _|  _ \ / _ \| \ | |
  | | | | |   | | | |_) | | | |  \| |
  | |_| | |___| | |  _ <| |_| | |\  |
   \___/|_____|_| |_| \_\\___/|_| \_|
'@
    if ($color -and [Console]::WindowWidth -lt 40) { $logo = "  U L T R O N" }
    Write-UltronLine $logo
    if ($env:OS -ne 'Windows_NT' -or
        ($env:PROCESSOR_ARCHITECTURE -ne 'AMD64' -and $env:PROCESSOR_ARCHITEW6432 -ne 'AMD64')) {
        throw 'This installer requires Windows x64.'
    }
    $base = 'https://github.com/Nightmare99/ultron/releases'
    $version = $env:ULTRON_VERSION
    if (!$version -or $version -eq 'latest') {
        $version = 'latest'
        $base += '/latest/download'
    }
    elseif ($version -cmatch '^v[0-9]+\.[0-9]+\.[0-9]+$') { $base += "/download/$version" }
    else { throw 'Set ULTRON_VERSION to latest or a tag such as v0.3.0.' }
    $bin = $env:ULTRON_BIN_DIR
    if (!$bin) { $bin = Join-Path $HOME '.local\bin' }
    $name = 'ultron-windows-amd64.zip'
    Write-Output "`n  Installer   /   Windows x64   /   $version`n"
    $tmp = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString())
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        Write-UltronLine '  1/4' "  Download   SHA256SUMS and $name"
        foreach ($file in @('SHA256SUMS', $name)) {
            Invoke-WebRequest -UseBasicParsing -Uri "$base/$file" -OutFile (Join-Path $tmp $file)
        }
        Write-UltronLine '  2/4' '  Verify     Checking SHA-256 against the release manifest'
        $checks = Get-Content (Join-Path $tmp 'SHA256SUMS')
        $archive = Join-Path $tmp $name
        $hash = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash
        if ($checks -notcontains "$hash  $name") { throw "Missing or incorrect SHA-256 for $name" }
        Write-UltronLine '  3/4' '  Unpack     Checksum matched. Testing the executable'
        Expand-Archive -LiteralPath $archive -DestinationPath $tmp
        $exe = Join-Path $tmp 'ultron.exe'
        $release = & $exe --version
        if ($LASTEXITCODE -ne 0) { throw 'Ultron could not run.' }
        Write-UltronLine '  4/4' "  Install    $bin\ultron.exe"
        New-Item -ItemType Directory -Force -Path $bin | Out-Null
        Copy-Item -LiteralPath $exe -Destination (Join-Path $bin 'ultron.exe') -Force
        Write-UltronLine "`n  Ready" "  $release"
        Write-Output "  Installed $bin\ultron.exe"
        if (($env:Path -split ';') -notcontains $bin) {
            Write-Output "  Add $bin to your user PATH to run ultron from any project."
        }
        Write-UltronLine "`n  ultron config" '   Set up models and accounts'
        Write-UltronLine '  ultron' "          Start in your project`n"
    } finally {
        Remove-Item -LiteralPath $tmp -Recurse -Force
    }
}
