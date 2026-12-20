# Portable Windows preview. Downloading the CLI does not grant Gateway access.
[CmdletBinding(DefaultParameterSetName='Install')]
param(
    [Parameter(ParameterSetName='Status', Mandatory)][switch]$Status,
    [Parameter(ParameterSetName='Uninstall', Mandatory)][switch]$Uninstall,
    [Parameter(ParameterSetName='Uninstall')][switch]$DryRun,
    [Parameter(ParameterSetName='Enroll', Mandatory)][uri]$Gateway,
    [Parameter(ParameterSetName='Enroll', Mandatory)][string]$Name,
    [Parameter(ParameterSetName='Upgrade', Mandatory)][switch]$Upgrade
)
& {
    Set-StrictMode -Version Latest
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    if ($env:OS -ne 'Windows_NT' -or -not [Environment]::Is64BitOperatingSystem) {
        throw 'This FarPilot preview requires 64-bit Windows.'
    }
    if (-not $env:LOCALAPPDATA) { throw 'LOCALAPPDATA is not set.' }
    $root = Join-Path $env:LOCALAPPDATA 'FarPilot'
    $dir = Join-Path $root 'preview'
    $exe = Join-Path $dir 'farpilot.exe'
    $expected = '@CLI_HASH@'
    $base = '@DOWNLOAD_ORIGIN@/downloads/@BUILD@'
    if ($expected -notmatch '^[a-f0-9]{64}$') { throw 'Use the packaged installer, not the source template.' }
    $managedInstaller = {
        # @MANAGED_INSTALLER@
    }
    foreach ($item in @($root, $dir, $exe)) {
        if ((Test-Path -LiteralPath $item) -and ((Get-Item -Force -LiteralPath $item).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'Refusing a linked FarPilot preview path.'
        }
    }
    if ($Status) {
        if (-not (Test-Path -LiteralPath $exe -PathType Leaf) -or (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash -ne $expected) {
            throw 'Matching preview not installed. Use the installed farpilot host status --json instead.'
        }
        & $exe host status --json
        if ($LASTEXITCODE -ne 0) { throw 'Cannot read Host status.' }
        return
    }
    if ($Uninstall) {
        $hasPreview = Test-Path -LiteralPath $exe -PathType Leaf
        if ($hasPreview -and (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash -ne $expected) {
            throw 'Preview differs from this package. Use its matching installer; no files removed.'
        }
        & $managedInstaller -Uninstall -DryRun:$DryRun
        if ($hasPreview) {
            if ($DryRun) { Write-Host 'Dry run: remove the matching preview executable only.' }
            else { Remove-Item -LiteralPath $exe -Force }
        }
        return
    }
    $configPath = Join-Path $root 'host.json'
    $identityPath = Join-Path $root 'host-identity.json'
    $enrolled = Test-Path -LiteralPath $configPath -PathType Leaf
    if ($Gateway -and $enrolled) { throw 'Already configured. Use -Status instead of enrolling again.' }
    if ($Gateway -and (-not $Gateway.IsAbsoluteUri -or $Gateway.Scheme -ne 'https' -or $Gateway.UserInfo -or
        $Gateway.Query -or $Gateway.Fragment -or $Gateway.AbsolutePath -ne '/' -or [string]::IsNullOrWhiteSpace($Name))) {
        throw 'Specify your own HTTPS Gateway origin and a nonempty Host name.'
    }
    if (-not $Gateway -and $enrolled -ne (Test-Path -LiteralPath $identityPath -PathType Leaf)) {
        throw 'Incomplete FarPilot enrollment. Restore the matching configuration and identity before continuing.'
    }
    if ($Upgrade -and (-not $enrolled -or -not (Test-Path -LiteralPath (Join-Path $root 'install-state.json') -PathType Leaf))) {
        throw 'No managed installation to upgrade. Run without -Upgrade first.'
    }
    if (-not $Upgrade -and (Get-Process -Name farpilot,farpilot-host-runner -ErrorAction SilentlyContinue)) {
        throw 'Stop the previous FarPilot Host first, then run this command again. Keep Herdr running.'
    }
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
    if ($Gateway) {
        $code = Read-Host "One-time enrollment code for $($Gateway.Authority)" -AsSecureString
        try {
            [System.Net.NetworkCredential]::new('', $code).Password | & $exe host setup --native --gateway $Gateway.AbsoluteUri --name $Name --enrollment-code-stdin
            if ($LASTEXITCODE -ne 0) { throw 'Host enrollment failed. No Host started.' }
        } finally {
            $code.Dispose()
        }
    } elseif (-not $enrolled) {
        Write-Host "FarPilot installed: $exe"
        Write-Host 'No Gateway configured. Nothing was registered or started.'
        Write-Host 'Ask your Gateway owner for an enrollment invitation, or self-host FarPilot.'
        Write-Host 'To enroll: run the saved installer with -Gateway https://your-gateway.example -Name Work'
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
    $choice = if ($Upgrade) { Read-Host '[B] Upgrade and start native background mode / [Enter] Exit' }
              else { Read-Host '[B] Background now and at sign-in / [S] Foreground / [P] Pair and foreground / [Enter] Exit' }
    if ($Upgrade -and $choice -ne 'B') { Write-Host 'Managed Host unchanged.'; return }
    if ($choice -eq 'B') {
        $zip = Join-Path $dir ([guid]::NewGuid().ToString('N') + '.zip')
        try {
            Invoke-WebRequest -UseBasicParsing -Uri "$base/managed.zip" -OutFile $zip -MaximumRedirection 0 -TimeoutSec 90
            & $managedInstaller -NativeBackground -LocalPackagePath $zip -LocalPackageVersion '@VERSION@' -LocalPackageSha256 '@ZIP_HASH@'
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
