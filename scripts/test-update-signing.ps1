param(
  [switch]$KeepArtifacts
)

$ErrorActionPreference = 'Stop'

$repo = Split-Path -Parent $PSScriptRoot
$work = Join-Path $repo '.tmp\w4-release\update-signing'
$manifestPath = Join-Path $work 'latest.json'
$signaturePath = Join-Path $work 'latest.json.sig'
$publicKeyPath = Join-Path $work 'latest.pubkey.b64'
$installerPath = Join-Path $work 'DoriyaMedia-0.2.0-x64-setup.exe'
$pfxPath = Join-Path $work 'test-update-key.pfx'

if (Test-Path -LiteralPath $work) {
  Remove-Item -LiteralPath $work -Recurse -Force
}
New-Item -ItemType Directory -Force -Path $work | Out-Null

$certificate = $null
try {
  $keySecret = [Convert]::ToBase64String(
    [System.Security.Cryptography.RandomNumberGenerator]::GetBytes(24)
  )
  $certificate = New-SelfSignedCertificate `
    -Type Custom `
    -Subject "CN=DoriyaMedia TEST ONLY update key $([guid]::NewGuid())" `
    -KeyAlgorithm RSA `
    -KeyLength 2048 `
    -HashAlgorithm SHA256 `
    -KeyExportPolicy Exportable `
    -KeySpec Signature `
    -CertStoreLocation 'Cert:\CurrentUser\My' `
    -NotAfter (Get-Date).AddDays(1)

  $secure = ConvertTo-SecureString -String $keySecret -AsPlainText -Force
  Export-PfxCertificate -Cert $certificate -FilePath $pfxPath -Password $secure | Out-Null

  $installerBytes = New-Object byte[] 4096
  [System.Security.Cryptography.RandomNumberGenerator]::Fill($installerBytes)
  [System.IO.File]::WriteAllBytes($installerPath, $installerBytes)

  & (Join-Path $repo 'scripts\publish-windows-update.ps1') `
    -Version '0.2.0' `
    -MinimumSupportedVersion '0.1.0' `
    -Sequence 5 `
    -InstallerPath $installerPath `
    -InstallerUrl 'https://updates.example.test/DoriyaMedia-0.2.0-x64-setup.exe' `
    -PfxPath $pfxPath `
    -PfxPassword $keySecret `
    -OutDir $work | Out-Null

  if (-not (Test-Path -LiteralPath $manifestPath) -or
      -not (Test-Path -LiteralPath $signaturePath) -or
      -not (Test-Path -LiteralPath $publicKeyPath)) {
    throw 'publisher did not produce manifest, signature, and public key'
  }

  $env:DORIYA_UPDATE_TEST_MANIFEST = $manifestPath
  $env:DORIYA_UPDATE_TEST_SIGNATURE = $signaturePath
  $env:DORIYA_UPDATE_TEST_PUBKEY = (Get-Content -LiteralPath $publicKeyPath -Raw).Trim()

  & cargo test `
    --manifest-path (Join-Path $repo 'clients\windows\src-tauri\Cargo.toml') `
    --test update_manifest_external `
    -- --ignored --nocapture
  if ($LASTEXITCODE -ne 0) {
    throw 'Rust verifier rejected the PowerShell-signed manifest'
  }

  'PASS: PowerShell publisher and Rust verifier agree; tampering is rejected.'
}
finally {
  Remove-Item Env:DORIYA_UPDATE_TEST_MANIFEST -ErrorAction SilentlyContinue
  Remove-Item Env:DORIYA_UPDATE_TEST_SIGNATURE -ErrorAction SilentlyContinue
  Remove-Item Env:DORIYA_UPDATE_TEST_PUBKEY -ErrorAction SilentlyContinue
  if ($certificate) {
    Remove-Item -LiteralPath ("Cert:\CurrentUser\My\" + $certificate.Thumbprint) -Force -ErrorAction SilentlyContinue
  }
  if (-not $KeepArtifacts -and (Test-Path -LiteralPath $work)) {
    Remove-Item -LiteralPath $work -Recurse -Force
  }
}
