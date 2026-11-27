param(
  [Parameter(Mandatory)][string[]]$Path,
  [string]$PfxPath = '',
  [string]$PfxBase64 = '',
  [string]$PfxPassword = $env:WINDOWS_SIGNING_PFX_PASSWORD,
  [string]$TimestampUrl = 'http://timestamp.digicert.com',
  [string]$ExpectedSignerSha256 = ''
)

$ErrorActionPreference = 'Stop'

function Find-SignTool {
  $command = Get-Command signtool.exe -ErrorAction SilentlyContinue
  if ($command) { return $command.Source }

  $kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
  if (Test-Path -LiteralPath $kits) {
    $candidates = Get-ChildItem -LiteralPath $kits -Directory |
      Sort-Object Name -Descending |
      ForEach-Object { Join-Path $_.FullName 'x64\signtool.exe' } |
      Where-Object { Test-Path -LiteralPath $_ }
    if ($candidates) { return $candidates[0] }
  }
  throw 'signtool.exe was not found (install the Windows SDK)'
}

if (-not $PfxPath -and -not $PfxBase64) {
  throw 'supply -PfxPath or -PfxBase64'
}
if (-not $PfxPassword) {
  throw 'the signing PFX credential is empty'
}
foreach ($file in $Path) {
  if (-not (Test-Path -LiteralPath $file)) {
    throw "missing file to sign: $file"
  }
}

$work = Join-Path $PSScriptRoot '..\..\.tmp\w4-release\signing'
New-Item -ItemType Directory -Force -Path $work | Out-Null
$temporaryPfx = $null
try {
  if (-not $PfxPath) {
    $temporaryPfx = Join-Path $work 'signing.pfx'
    [System.IO.File]::WriteAllBytes($temporaryPfx, [Convert]::FromBase64String($PfxBase64))
    $PfxPath = $temporaryPfx
  }

  $signtool = Find-SignTool
  foreach ($file in $Path) {
    & $signtool sign /fd SHA256 /f $PfxPath /p $PfxPassword `
      /tr $TimestampUrl /td SHA256 $file
    if ($LASTEXITCODE -ne 0) {
      throw "signtool failed for $file"
    }
  }

  & (Join-Path $PSScriptRoot 'verify-release.ps1') `
    -Path $Path `
    -ExpectedSignerSha256 $ExpectedSignerSha256
}
finally {
  if ($temporaryPfx -and (Test-Path -LiteralPath $temporaryPfx)) {
    Remove-Item -LiteralPath $temporaryPfx -Force
  }
}
