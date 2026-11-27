param(
  [int]$ParentPid,
  [string]$Version = ''
)

$ErrorActionPreference = 'Stop'

if ($Version) {
  $env:WEBVIEW2_BROWSER_EXECUTABLE_FOLDER =
    "C:\Users\Administrator\DoriyaMedia\.tmp-webview2-runtime$Version\extracted\contentFiles\any\any\WebView2"
}

$exe = 'C:\Users\Administrator\DoriyaMedia\clients\windows\src-tauri\target\debug\doriyamedia-windows.exe'
$before = Get-Date
$process = Start-Process -FilePath $exe -PassThru
Start-Sleep -Seconds 4

$children = Get-CimInstance Win32_Process |
  Where-Object {
    $_.Name -eq 'msedgewebview2.exe' -and
    $_.ParentProcessId -eq $process.Id
  }
$events = Get-WinEvent -FilterHashtable @{
  LogName = 'Application'
  StartTime = $before
  Id = 1000
} -ErrorAction SilentlyContinue |
  Where-Object { $_.Message -match 'msedgewebview2' }

[pscustomobject]@{
  AppPid = $process.Id
  AppAlive = [bool](Get-Process -Id $process.Id -ErrorAction SilentlyContinue)
  MainWindow = (Get-Process -Id $process.Id -ErrorAction SilentlyContinue).MainWindowHandle
  BrowserChildren = @($children).Count
  CrashEvents = @($events).Count
}

$children | Select-Object ProcessId, ParentProcessId, CreationDate, CommandLine | Format-List
$events | Select-Object TimeCreated, Message | Format-List
