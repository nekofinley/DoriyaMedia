param(
  [Parameter(Mandatory)][string]$Version,
  [Parameter(Mandatory)][string]$MinimumSupportedVersion,
  [Parameter(Mandatory)][long]$Sequence,
  [Parameter(Mandatory)][string]$InstallerPath,
  [Parameter(Mandatory)][string]$InstallerUrl,
  [Parameter(Mandatory)][string]$PfxPath,
  [Parameter(Mandatory)][string]$PfxPassword,
  [Parameter(Mandatory)][string]$OutDir,
  [string]$Channel = 'stable',
  [string]$PublishedAt = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ'),
  [string[]]$RevokedVersions = @(),
  [string]$NotesUrl = ''
)

$ErrorActionPreference = 'Stop'

if ($Version -notmatch '^\d+\.\d+\.\d+$') {
  throw "Version must be major.minor.patch: $Version"
}
if ($MinimumSupportedVersion -notmatch '^\d+\.\d+\.\d+$') {
  throw "MinimumSupportedVersion must be major.minor.patch"
}
if ($PublishedAt -notmatch '^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$') {
  throw 'PublishedAt must be UTC RFC3339 without fractional seconds'
}
if ($InstallerUrl -notmatch '^https://') {
  throw 'InstallerUrl must use HTTPS'
}
if ($InstallerPath -notmatch '\.(exe|msi)$') {
  throw 'InstallerPath must be an .exe or .msi'
}
if (-not (Test-Path -LiteralPath $InstallerPath)) {
  throw "missing installer: $InstallerPath"
}

$installer = Get-Item -LiteralPath $InstallerPath
if ($installer.Length -le 0 -or $installer.Length -gt 512MB) {
  throw 'installer size is outside the accepted range'
}
$sha256 = (Get-FileHash -LiteralPath $installer.FullName -Algorithm SHA256).Hash.ToLowerInvariant()

$manifest = [ordered]@{
  schema_version = 1
  product = 'doriya-windows'
  channel = $Channel
  version = $Version
  minimum_supported_version = $MinimumSupportedVersion
  sequence = $Sequence
  published_at = $PublishedAt
  revoked_versions = @($RevokedVersions)
  installer = [ordered]@{
    url = $InstallerUrl
    sha256 = $sha256
    size = $installer.Length
  }
}
if ($NotesUrl) {
  if ($NotesUrl -notmatch '^https://') { throw 'NotesUrl must use HTTPS' }
  $manifest.notes_url = $NotesUrl
}

$json = $manifest | ConvertTo-Json -Depth 5
$utf8 = New-Object System.Text.UTF8Encoding($false)
$manifestBytes = $utf8.GetBytes($json)
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$manifestPath = Join-Path $OutDir 'latest.json'
[System.IO.File]::WriteAllBytes($manifestPath, $manifestBytes)

# Do not embed a newline in the signed document; the signature must cover the
# exact bytes that clients download.
$certificate = [System.Security.Cryptography.X509Certificates.X509Certificate2]::new(
  $PfxPath,
  $PfxPassword,
  [System.Security.Cryptography.X509Certificates.X509KeyStorageFlags]::EphemeralKeySet
)
$rsa = [System.Security.Cryptography.X509Certificates.RSACertificateExtensions]::GetRSAPrivateKey($certificate)
if (-not $rsa) { throw 'the PFX does not contain an RSA private key' }
try {
  $signature = $rsa.SignData(
    $manifestBytes,
    [System.Security.Cryptography.HashAlgorithmName]::SHA256,
    [System.Security.Cryptography.RSASignaturePadding]::Pkcs1
  )
  $signaturePath = Join-Path $OutDir 'latest.json.sig'
  [System.IO.File]::WriteAllText(
    $signaturePath,
    [Convert]::ToBase64String($signature) + "`n",
    $utf8
  )

  $parameters = $rsa.ExportParameters($false)
  $exponent = $parameters.Exponent
  $modulus = $parameters.Modulus
  $header = New-Object System.IO.MemoryStream
  $writer = New-Object System.IO.BinaryWriter($header)
  $writer.Write([uint32]0x31415352)
  $writer.Write([uint32]($rsa.KeySize))
  $writer.Write([uint32]$exponent.Length)
  $writer.Write([uint32]$modulus.Length)
  $writer.Write([uint32]0)
  $writer.Write([uint32]0)
  $writer.Write($exponent)
  $writer.Write($modulus)
  $writer.Flush()
  $blob = $header.ToArray()
  $writer.Dispose()
  $header.Dispose()
  [System.IO.File]::WriteAllText(
    (Join-Path $OutDir 'latest.pubkey.b64'),
    [Convert]::ToBase64String($blob) + "`n",
    $utf8
  )
}
finally {
  $rsa.Dispose()
  $certificate.Dispose()
}

[pscustomobject]@{
  Manifest = $manifestPath
  Signature = Join-Path $OutDir 'latest.json.sig'
  PublicKey = Join-Path $OutDir 'latest.pubkey.b64'
  Version = $Version
  Sequence = $Sequence
  InstallerSha256 = $sha256
  InstallerBytes = $installer.Length
} | Format-List
