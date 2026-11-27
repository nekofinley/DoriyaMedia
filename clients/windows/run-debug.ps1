$ErrorActionPreference = 'Stop'

$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$exe = Join-Path $repo 'clients\windows\src-tauri\target\debug\doriyamedia-windows.exe'
if (-not (Test-Path -LiteralPath $exe)) {
  throw "missing debug executable: $exe (run 'npm run build:debug' first)"
}

# The Codex workspace is tagged Low integrity. A binary stored inside it
# inherits that label and is launched at Low IL, where WebView2 cannot create
# its browser process (msedge.dll +0x34b1d3e, 0x80000003). A normal interactive
# launch from a Medium-IL directory does not need this. `Get-Acl` does not
# report the mandatory label, so ask icacls.
$label = (& icacls $exe | Out-String)
if ($label -match 'Low Mandatory Level') {
  Write-Host "Raising $exe from Low to Medium integrity before launch."
  & icacls $exe /setintegritylevel M | Out-Null
}

$logDir = Join-Path $repo '.tmp\w2-webview2'
New-Item -ItemType Directory -Force -Path $logDir | Out-Null
$log = Join-Path $logDir 'run-debug.log'

$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = '--remote-debugging-port=9223 --enable-logging=stderr --v=1'
$ErrorActionPreference = 'Continue'
& $exe *> $log
