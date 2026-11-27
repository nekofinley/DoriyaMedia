$ErrorActionPreference = 'Stop'

$before = Get-Date
$edge = 'C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe'
$arguments = @(
  '--headless=new',
  '--disable-gpu',
  '--no-first-run',
  '--user-data-dir=C:\Users\Administrator\DoriyaMedia\.tmp-edge-probe2',
  '--dump-dom',
  'http://127.0.0.1:1420/'
)
Start-Process -FilePath $edge -ArgumentList $arguments -Wait `
  -RedirectStandardOutput 'C:\Users\Administrator\DoriyaMedia\.tmp-edge-probe2.out' `
  -RedirectStandardError 'C:\Users\Administrator\DoriyaMedia\.tmp-edge-probe2.err'

Get-Content 'C:\Users\Administrator\DoriyaMedia\.tmp-edge-probe2.out' -Raw
Get-Content 'C:\Users\Administrator\DoriyaMedia\.tmp-edge-probe2.err' -Tail 30
Get-WinEvent -FilterHashtable @{
  LogName = 'Application'
  StartTime = $before
  Id = 1000
} -ErrorAction SilentlyContinue |
  Where-Object { $_.Message -match 'msedge' } |
  Select-Object TimeCreated, Message |
  Format-List
