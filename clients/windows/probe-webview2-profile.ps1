param(
  [string]$DataDirectory = (Join-Path $env:LOCALAPPDATA 'DoriyaMedia\windows-client\WebView2'),
  [int]$WaitSeconds = 7,
  [switch]$Detail,
  [switch]$KeepRunning
)

$ErrorActionPreference = 'Stop'

$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$exe = Join-Path $repo 'clients\windows\src-tauri\target\debug\doriyamedia-windows.exe'
if (-not (Test-Path -LiteralPath $exe)) {
  throw "missing debug executable: $exe"
}

$base = Join-Path $repo '.tmp\w2-webview2'
New-Item -ItemType Directory -Force -Path $base | Out-Null
New-Item -ItemType Directory -Force -Path $DataDirectory | Out-Null
$out = Join-Path $base 'profile-probe.out.log'
$err = Join-Path $base 'profile-probe.err.log'
Remove-Item $out, $err -ErrorAction SilentlyContinue

$env:WEBVIEW2_USER_DATA_FOLDER = $DataDirectory
$before = Get-Date
$process = Start-Process -FilePath $exe -PassThru -RedirectStandardOutput $out -RedirectStandardError $err
Start-Sleep -Seconds $WaitSeconds

$alive = Get-Process -Id $process.Id -ErrorAction SilentlyContinue
$children = @(Get-CimInstance Win32_Process |
  Where-Object { $_.Name -eq 'msedgewebview2.exe' -and $_.ParentProcessId -eq $process.Id })
$events = @(Get-WinEvent -FilterHashtable @{
    LogName = 'Application'
    StartTime = $before
    Id = 1000
  } -ErrorAction SilentlyContinue | Where-Object { $_.Message -match 'msedgewebview2' })
$ebwebview = Join-Path $DataDirectory 'EBWebView'
$files = if (Test-Path -LiteralPath $ebwebview) {
  @(Get-ChildItem -LiteralPath $ebwebview -Recurse -File -ErrorAction SilentlyContinue)
} else {
  @()
}

$result = [pscustomobject]@{
  DataDirectory = $DataDirectory
  AppAlive = [bool]$alive
  MainWindow = if ($alive) { $alive.MainWindowHandle } else { 0 }
  BrowserChildren = $children.Count
  CrashEvents = $events.Count
  EBWebView = Test-Path -LiteralPath $ebwebview
  ProfileFiles = $files.Count
  ProfileBytes = ($files | Measure-Object Length -Sum).Sum
}
Write-Host ($result | Format-List | Out-String)

if ($Detail) {
  $children | Select-Object ProcessId, CreationDate, CommandLine | Format-List
  $events | Select-Object TimeCreated, Message | Format-List
  Get-Content -LiteralPath $err -Tail 20 -ErrorAction SilentlyContinue
}

if (-not $KeepRunning -and $alive) {
  Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
}
$result
