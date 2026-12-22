# Install from GitHub Releases using Windows PowerShell or PowerShell 7.
& {
    $ErrorActionPreference = 'Stop'
    if ($env:OS -ne 'Windows_NT' -or
        ($env:PROCESSOR_ARCHITECTURE -ne 'AMD64' -and $env:PROCESSOR_ARCHITEW6432 -ne 'AMD64')) {
        throw 'This installer requires Windows x64.'
    }
    $base = 'https://github.com/Nightmare99/ultron/releases'
    $version = $env:ULTRON_VERSION
    if (!$version -or $version -eq 'latest') { $base += '/latest/download' }
    elseif ($version -cmatch '^v[0-9]+\.[0-9]+\.[0-9]+$') { $base += "/download/$version" }
    else { throw 'Set ULTRON_VERSION to latest or a tag such as v0.2.0.' }
    $bin = $env:ULTRON_BIN_DIR
    if (!$bin) { $bin = Join-Path $HOME '.local\bin' }
    $name = 'ultron-windows-amd64.zip'
    $tmp = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString())
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        foreach ($file in @('SHA256SUMS', $name)) {
            Invoke-WebRequest -UseBasicParsing -Uri "$base/$file" -OutFile (Join-Path $tmp $file)
        }
        $checks = Get-Content (Join-Path $tmp 'SHA256SUMS')
        $archive = Join-Path $tmp $name
        $hash = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash
        if ($checks -notcontains "$hash  $name") { throw "Missing or incorrect SHA-256 for $name" }
        Expand-Archive -LiteralPath $archive -DestinationPath $tmp
        $exe = Join-Path $tmp 'ultron.exe'
        & $exe --version
        if ($LASTEXITCODE -ne 0) { throw 'Ultron could not run.' }
        New-Item -ItemType Directory -Force -Path $bin | Out-Null
        Copy-Item -LiteralPath $exe -Destination (Join-Path $bin 'ultron.exe') -Force
        Write-Output "Installed $bin\ultron.exe"
        if (($env:Path -split ';') -notcontains $bin) {
            Write-Output "Add $bin to your user PATH to run ultron from any project."
        }
    } finally {
        Remove-Item -LiteralPath $tmp -Recurse -Force
    }
}
