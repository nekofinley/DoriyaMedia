param(
  [Parameter(Mandatory)][string[]]$Path,
  [string]$ExpectedSignerSha256 = '',
  [string]$MpvPath = '',
  [string]$ExpectedMpvSignerSha256 = '',
  [switch]$AllowUntrustedTestCert
)

$ErrorActionPreference = 'Stop'

function Get-Sha256Thumbprint([System.Security.Cryptography.X509Certificates.X509Certificate2]$Certificate) {
  $sha = [System.Security.Cryptography.SHA256]::Create()
  try { $hash = $sha.ComputeHash($Certificate.RawData) } finally { $sha.Dispose() }
  return ([System.BitConverter]::ToString($hash)).Replace('-', '').ToLowerInvariant()
}

function Assert-SignedFile([string]$File, [string]$Pin, [string]$Label) {
  if (-not (Test-Path -LiteralPath $File)) {
    throw "missing $Label file: $File"
  }
  $signature = Get-AuthenticodeSignature -LiteralPath $File
  $accepted = @('Valid')
  if ($AllowUntrustedTestCert) { $accepted += @('UnknownError', 'NotTrusted') }
  if ($signature.Status -notin $accepted) {
    throw "$Label is not validly signed: $($signature.Status) $($signature.StatusMessage)"
  }
  if (-not $signature.SignerCertificate) {
    throw "$Label has no signer certificate"
  }
  $thumbprint = Get-Sha256Thumbprint $signature.SignerCertificate
  if ($Pin -and $thumbprint -ne $Pin.ToLowerInvariant()) {
    throw "$Label signer pin mismatch: $thumbprint"
  }
  [pscustomobject]@{
    Label = $Label
    File = [System.IO.Path]::GetFileName($File)
    Status = $signature.Status
    SignerSha256 = $thumbprint
    SignerSubject = $signature.SignerCertificate.Subject
  }
}

$results = foreach ($file in $Path) {
  Assert-SignedFile $file $ExpectedSignerSha256 'installer'
}
if ($MpvPath -or $ExpectedMpvSignerSha256) {
  if (-not $MpvPath -or -not $ExpectedMpvSignerSha256) {
    throw 'MpvPath and ExpectedMpvSignerSha256 must be supplied together'
  }
  $results += Assert-SignedFile $MpvPath $ExpectedMpvSignerSha256 'mpv sidecar'
}

$results | Format-Table -AutoSize
'PASS: Authenticode signatures and signer pins are valid.'
