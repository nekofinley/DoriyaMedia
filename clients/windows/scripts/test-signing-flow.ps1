param(
  [switch]$KeepArtifacts
)

$ErrorActionPreference = 'Stop'

$repo = Split-Path -Parent (Split-Path -Parent (Split-Path -Parent $PSScriptRoot))
$work = Join-Path $repo '.tmp\w4-release\authenticode'
$sample = Join-Path $repo 'clients\windows\src-tauri\target\debug\doriyamedia-windows.exe'
$signed = Join-Path $work 'doriyamedia-signed-test.exe'

if (-not (Test-Path -LiteralPath $sample)) {
  throw "missing debug executable for the signing smoke: $sample"
}
if (Test-Path -LiteralPath $work) {
  Remove-Item -LiteralPath $work -Recurse -Force
}
New-Item -ItemType Directory -Force -Path $work | Out-Null
Copy-Item -LiteralPath $sample -Destination $signed

$certificate = $null
try {
  $certificate = New-SelfSignedCertificate `
    -Type CodeSigningCert `
    -Subject "CN=DoriyaMedia TEST ONLY Authenticode $([guid]::NewGuid())" `
    -KeyUsage DigitalSignature `
    -KeyExportPolicy NonExportable `
    -CertStoreLocation 'Cert:\CurrentUser\My' `
    -NotAfter (Get-Date).AddDays(1)

  $signtool = Get-Command signtool.exe -ErrorAction SilentlyContinue
  if (-not $signtool) {
    $kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
    $signtool = Get-ChildItem -LiteralPath $kits -Directory |
      Sort-Object Name -Descending |
      ForEach-Object { Join-Path $_.FullName 'x64\signtool.exe' } |
      Where-Object { Test-Path -LiteralPath $_ } |
      Select-Object -First 1
  } else {
    $signtool = $signtool.Source
  }
  if (-not $signtool) { throw 'signtool.exe not found' }

  & $signtool sign /fd SHA256 /sha1 $certificate.Thumbprint $signed
  if ($LASTEXITCODE -ne 0) { throw 'signtool sign failed' }

  $sha = [System.Security.Cryptography.SHA256]::Create()
  try { $hash = $sha.ComputeHash($certificate.RawData) } finally { $sha.Dispose() }
  $pin = ([System.BitConverter]::ToString($hash)).Replace('-', '').ToLowerInvariant()

  & (Join-Path $PSScriptRoot 'verify-release.ps1') `
    -Path $signed -ExpectedSignerSha256 $pin -AllowUntrustedTestCert

  $rejected = $false
  try {
    & (Join-Path $PSScriptRoot 'verify-release.ps1') `
      -Path $signed -ExpectedSignerSha256 ('0' * 64) -AllowUntrustedTestCert | Out-Null
  } catch {
    $rejected = $true
  }
  if (-not $rejected) {
    throw 'a wrong signer pin was not rejected'
  }
  'PASS: Authenticode signature verifies and a wrong signer pin is rejected.'
}
finally {
  if ($certificate) {
    Remove-Item -LiteralPath ("Cert:\CurrentUser\My\" + $certificate.Thumbprint) -Force -ErrorAction SilentlyContinue
  }
  if (-not $KeepArtifacts -and (Test-Path -LiteralPath $work)) {
    Remove-Item -LiteralPath $work -Recurse -Force
  }
}
