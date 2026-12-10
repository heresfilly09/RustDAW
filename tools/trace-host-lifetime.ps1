[CmdletBinding()]
param(
    [string]$HostPath = 'C:\Users\user\RustDAW\reference\reference-host.exe',
    [string]$LogPath = '',
    [switch]$Run
)

$ErrorActionPreference = 'Stop'
Write-Warning 'The cdb trace does not work for reference-host 26.1.0.5530: reference-host exits under cdb. Use tools/trace-host-lifetime-frida.py instead.'

$scriptRoot = $PSScriptRoot
if (-not $scriptRoot) {
    $scriptRoot = Split-Path -Parent $MyInvocation.MyCommand.Path
}
if (-not $LogPath) {
    $LogPath = Join-Path $scriptRoot 'lifetime-trace.log'
}
$traceScript = Join-Path $scriptRoot 'trace-host-lifetime.wds'

if (-not (Test-Path -LiteralPath $HostPath)) {
    Write-Error "Host not found: $HostPath"
    exit 1
}
if (-not (Test-Path -LiteralPath $traceScript)) {
    Write-Error "Trace script not found: $traceScript"
    exit 1
}

$cdbPath = $null
$cdb = Get-Command cdb.exe -ErrorAction SilentlyContinue
if ($cdb) {
    $cdbPath = $cdb.Source
}
if (-not $cdbPath) {
    $candidates = @(
        (Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\Debuggers\x64\cdb.exe'),
        (Join-Path $env:ProgramFiles 'Windows Kits\10\Debuggers\x64\cdb.exe')
    )
    foreach ($candidate in $candidates) {
        if ($candidate -and (Test-Path -LiteralPath $candidate)) {
            $cdbPath = $candidate
            break
        }
    }
}
$commandLine = "cdb.exe -G -logo `"$LogPath`" -cfr `"$traceScript`" `"$HostPath`""

if (-not $Run) {
    Write-Host 'Dry run. No app was started.'
    Write-Host "Command: $commandLine"
    Write-Host 'Add -Run to start the trace. Close the reference DAW to end it.'
    exit 0
}

if (-not $cdbPath) {
    Write-Error 'cdb.exe not found. Install Debugging Tools for Windows (Windows SDK).'
    exit 1
}

Write-Host "Starting trace. Log: $LogPath"
$hostDir = Split-Path -Parent $HostPath
Push-Location -LiteralPath $hostDir
try {
    & $cdbPath -G -logo $LogPath -cfr $traceScript $HostPath
    $code = $LASTEXITCODE
}
finally {
    Pop-Location
}
Write-Host "cdb exit code: $code"
Write-Host "Log: $LogPath"
exit $code
