param(
    [Parameter(Mandatory)][ValidatePattern('^[a-f0-9]{40}$')][string]$Build,
    [Parameter(Mandatory)][string]$Directory,
    [ValidatePattern('^https://[A-Za-z0-9][A-Za-z0-9.-]*(:[0-9]{1,5})?\z')]
    [string]$DownloadOrigin = 'https://farpilot.polly.wang'
)
$ErrorActionPreference = 'Stop'
$cli = Join-Path $Directory 'farpilot.exe'
$runner = Join-Path $Directory 'farpilot-host-runner.exe'
$zip = Join-Path $Directory 'managed.zip'
$version = & $cli --version
if ($LASTEXITCODE -ne 0 -or $version -notmatch '^farpilot (\d+\.\d+\.\d+)$') { throw 'Unexpected CLI version' }
$packageVersion = $Matches[1]
Compress-Archive -LiteralPath @($cli, $runner) -DestinationPath $zip -Force
$template = Get-Content -LiteralPath (Join-Path $PSScriptRoot 'install.ps1') -Raw
$managed = Get-Content -LiteralPath (Join-Path $PSScriptRoot '../windows/install.ps1') -Raw
$script = $template.Replace('@BUILD@', $Build).Replace('@VERSION@', $packageVersion)
$script = $script.Replace('@DOWNLOAD_ORIGIN@', $DownloadOrigin)
$script = $script.Replace('@CLI_HASH@', (Get-FileHash $cli -Algorithm SHA256).Hash)
$script = $script.Replace('@ZIP_HASH@', (Get-FileHash $zip -Algorithm SHA256).Hash)
$script = $script.Replace('# @MANAGED_INSTALLER@', $managed)
$tokens = $null
$errors = $null
[void][System.Management.Automation.Language.Parser]::ParseInput($script, [ref]$tokens, [ref]$errors)
if ($errors.Count) { throw $errors[0] }
Set-Content -LiteralPath (Join-Path $Directory 'install.ps1') -Value $script -Encoding utf8NoBOM
