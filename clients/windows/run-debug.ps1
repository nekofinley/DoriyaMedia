$ErrorActionPreference = 'Stop'

$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = '--remote-debugging-port=9223 --enable-logging=stderr --v=1'
& 'C:\Users\Administrator\DoriyaMedia\clients\windows\src-tauri\target\debug\doriyamedia-windows.exe' *> 'C:\Users\Administrator\DoriyaMedia\clients\windows\w2-pass-env.log'
