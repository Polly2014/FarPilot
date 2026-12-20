# Portable Windows preview. Downloading the CLI does not grant Gateway access.
& {
    Set-StrictMode -Version Latest
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    if ($env:OS -ne 'Windows_NT' -or -not [Environment]::Is64BitOperatingSystem) {
        throw 'This FarPilot preview requires 64-bit Windows.'
    }
    $root = Join-Path $env:LOCALAPPDATA 'FarPilot'
    $configPath = Join-Path $root 'host.json'
    $identityPath = Join-Path $root 'host-identity.json'
    $enrolled = Test-Path -LiteralPath $configPath -PathType Leaf
    if ($enrolled -ne (Test-Path -LiteralPath $identityPath -PathType Leaf)) {
        throw 'Incomplete FarPilot enrollment. Restore the matching configuration and identity before continuing.'
    }
    if (Get-Process -Name farpilot,farpilot-host-runner -ErrorAction SilentlyContinue) {
        throw 'Stop the previous FarPilot Host first, then run this command again. Keep Herdr running.'
    }
    $expected = '@CLI_HASH@'
    $base = 'https://farpilot.polly.wang/downloads/@BUILD@'
    if ($expected -notmatch '^[a-f0-9]{64}$') { throw 'Use the packaged installer, not the source template.' }
    $dir = Join-Path $root 'preview'
    $exe = Join-Path $dir 'farpilot.exe'
    [IO.Directory]::CreateDirectory($dir) | Out-Null
    if ((Get-Item -LiteralPath $dir).Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw 'The preview directory must not be a link.'
    }
    if (-not (Test-Path -LiteralPath $exe -PathType Leaf) -or
        (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash -ne $expected) {
        Write-Host 'Downloading FarPilot for Windows x64...'
        $tmp = Join-Path $dir ([guid]::NewGuid().ToString('N') + '.tmp')
        try {
            Invoke-WebRequest -UseBasicParsing -Uri "$base/farpilot.exe" -OutFile $tmp -MaximumRedirection 0 -TimeoutSec 90
            if ((Get-FileHash -LiteralPath $tmp -Algorithm SHA256).Hash -ne $expected) {
                throw 'FarPilot download failed SHA-256 verification. Nothing was started.'
            }
            if ([IO.File]::Exists($exe)) {
                [IO.File]::Replace($tmp, $exe, [NullString]::Value)
            } else {
                [IO.File]::Move($tmp, $exe)
            }
        } finally {
            if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Force }
        }
    }
    if ((Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash -ne $expected) {
        throw 'Installed FarPilot failed SHA-256 verification.'
    }
    if (-not $enrolled) {
        Write-Host "FarPilot installed: $exe"
        Write-Host 'No Gateway configured. Nothing was registered or started.'
        Write-Host 'Ask your Gateway owner for an enrollment invitation, or self-host FarPilot.'
        Write-Host 'Setup help: & "$env:LOCALAPPDATA\FarPilot\preview\farpilot.exe" host setup --help'
        return
    }
    $config = Get-Content -LiteralPath $configPath -Encoding UTF8 -Raw | ConvertFrom-Json
    $gateway = [uri]$config.gateway_https
    if (-not $gateway.IsAbsoluteUri -or $gateway.Scheme -ne 'https' -or $gateway.UserInfo) {
        throw 'Invalid enrolled HTTPS Gateway. Configuration left unchanged.'
    }
    $herdr = $config.herdr_executable
    if (-not [IO.Path]::IsPathRooted($herdr) -or [IO.Path]::GetFileName($herdr) -ine 'herdr.exe' -or
        -not (Test-Path -LiteralPath $herdr -PathType Leaf)) {
        throw 'The enrolled Herdr executable is missing. Check the saved Host configuration.'
    }
    $version = & $herdr --version
    if ($LASTEXITCODE -ne 0 -or "$version".Trim() -ne 'herdr 0.9.5') {
        throw 'This preview requires Herdr TUI 0.9.5.'
    }
    & $exe host native-check
    if ($LASTEXITCODE -ne 0) { throw 'Start the configured Herdr TUI session and retry.' }
    Write-Host "Registered Gateway: $($gateway.Authority)"
    Write-Host 'B installs the unsigned managed CLI + runner, updates user PATH, and enables the FarPilot Host task at your Windows sign-in.'
    $choice = Read-Host '[B] Background now and at sign-in / [S] Foreground / [P] Pair and foreground / [Enter] Exit'
    if ($choice -eq 'B') {
        $zip = Join-Path $dir ([guid]::NewGuid().ToString('N') + '.zip')
        try {
            Invoke-WebRequest -UseBasicParsing -Uri "$base/managed.zip" -OutFile $zip -MaximumRedirection 0 -TimeoutSec 90
            & {
                # @MANAGED_INSTALLER@
            } -NativeBackground -LocalPackagePath $zip -LocalPackageVersion '@VERSION@' -LocalPackageSha256 '@ZIP_HASH@'
        } finally {
            if (Test-Path -LiteralPath $zip) { Remove-Item -LiteralPath $zip -Force }
        }
        Write-Host 'FarPilot Host online. You can close this window. To stop: Stop-ScheduledTask -TaskName "FarPilot Host"'
        return
    }
    if ($choice -eq 'P') {
        Write-Host 'Copy the next command to your Mac within 5 minutes. Keep it private.'
        & $exe host pair --native
        if ($LASTEXITCODE -ne 0) { throw 'Gateway pairing failed. Host not started.' }
    } elseif ($choice -ne 'S') {
        Write-Host 'Host not started.'
        return
    }
    Write-Host 'Starting FarPilot Host. Keep this window open; Ctrl+C stops it.'
    $previous = $env:FARPILOT_NATIVE_BRIDGE
    try {
        $env:FARPILOT_NATIVE_BRIDGE = '1'
        & $exe host start
        if ($LASTEXITCODE -ne 0) { throw 'FarPilot Host exited with an error.' }
    } finally {
        $env:FARPILOT_NATIVE_BRIDGE = $previous
    }
}
