<#
.SYNOPSIS
  Removes scratch files and build outputs that agents and local runs leave behind.

.DESCRIPTION
  Default: scratch (.tmp, .tmp-*, root *.tmp/*.log/*.out/*.err, WebView/Chrome probe
  profiles, $env:TEMP\doriya-*) plus build outputs (cargo target, bin/obj, dist,
  coverage, root *.exe). Dependency installs and runtime data are kept unless asked.
  Never touches tracked files, config.json, data/*.db or internal/web/dist.

.EXAMPLE
  .\scripts\clean-workspace.ps1 -DryRun
  .\scripts\clean-workspace.ps1
  .\scripts\clean-workspace.ps1 -KeepBuild
  .\scripts\clean-workspace.ps1 -IncludeDeps -IncludeHlsCache
#>
[CmdletBinding()]
param(
  [switch]$DryRun,
  [switch]$KeepBuild,
  [switch]$IncludeDeps,
  [switch]$IncludeHlsCache
)

$ErrorActionPreference = 'Stop'
$root = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..')).TrimEnd('\')
$tempRoot = [System.IO.Path]::GetFullPath([System.IO.Path]::GetTempPath()).TrimEnd('\')
$targets = New-Object System.Collections.Generic.List[string]

function Add-Target([string]$path) {
  if (Test-Path -LiteralPath $path) {
    $targets.Add([System.IO.Path]::GetFullPath($path))
  }
}

function Add-Children([string]$dir, [string]$pattern, [switch]$Directory, [switch]$File) {
  if (-not (Test-Path -LiteralPath $dir)) { return }
  $params = @{ LiteralPath = $dir; Force = $true }
  if ($Directory) { $params.Directory = $true }
  if ($File) { $params.File = $true }
  Get-ChildItem @params | Where-Object { $_.Name -like $pattern } | ForEach-Object { $targets.Add($_.FullName) }
}

function Add-Rel([string]$relative) { Add-Target (Join-Path $root $relative) }

# --- scratch ---------------------------------------------------------------
Add-Rel '.tmp'
Add-Children $root '.tmp-*'
foreach ($pattern in '*.tmp', '*.log', '*.out', '*.err', '_*.txt', 'vlc-help.txt') {
  Add-Children $root $pattern -File
}
Add-Children (Join-Path $root 'clients\windows') '*.log' -File
Add-Children (Join-Path $root 'clients\windows') 'w2-*.png' -File
Add-Children (Join-Path $root 'clients\windows\src-tauri') '.tmp-*'
Add-Children (Join-Path $root '.uitest') 'chrome-*' -Directory
Add-Rel '.uitest\shots'
Add-Rel '.uitest\tmp'
Add-Rel '.netprobe'
Add-Rel 'data-test-run'
Add-Rel 'spikes\windows-player\winui-libvlcsharp\.tmp'
Add-Rel 'spikes\windows-player\winui-libvlcsharp\.nuget-http-cache'
Add-Rel 'spikes\windows-player\fixtures\__pycache__'
Get-ChildItem -LiteralPath $tempRoot -Force -ErrorAction SilentlyContinue |
  Where-Object { $_.Name -match '^doriya-' } |
  ForEach-Object { $targets.Add($_.FullName) }

# --- build outputs -----------------------------------------------------------
if (-not $KeepBuild) {
  Add-Rel 'coverage'
  Add-Children $root '*.exe' -File
  Add-Children $root '*.exe~' -File
  Add-Rel 'webui\dist'
  foreach ($app in 'clients\windows', 'spikes\windows-player\tauri-mpv') {
    Add-Rel "$app\dist"
    Add-Rel "$app\src-tauri\target"
    Add-Rel "$app\src-tauri\gen"
  }
  foreach ($sub in 'src', 'tests', 'tools') {
    $dir = Join-Path $root "spikes\windows-player\winui-libvlcsharp\$sub"
    if (Test-Path -LiteralPath $dir) {
      Get-ChildItem -LiteralPath $dir -Recurse -Directory -Force |
        Where-Object { $_.Name -in 'bin', 'obj', 'TestResults' } |
        ForEach-Object { $targets.Add($_.FullName) }
    }
  }
  foreach ($app in 'spikes\android-player', 'clients\android') {
    Add-Rel "$app\build"
    Add-Rel "$app\.gradle"
    Add-Rel "$app\.kotlin"
    foreach ($sub in 'app', 'core\network', 'core\security', 'core\player', 'feature\library', 'feature\player') {
      Add-Rel "$app\$sub\build"
    }
  }
}

# --- optional ----------------------------------------------------------------
if ($IncludeDeps) {
  foreach ($rel in 'node_modules', 'webui\node_modules', 'clients\windows\node_modules',
    'spikes\windows-player\tauri-mpv\node_modules',
    'spikes\windows-player\winui-libvlcsharp\.packages',
    'spikes\windows-player\winui-libvlcsharp\.dotnet') {
    Add-Rel $rel
  }
}
if ($IncludeHlsCache) {
  Add-Rel 'data\cache\hls'
}

# --- remove ------------------------------------------------------------------
$unique = $targets | Sort-Object -Unique | Where-Object {
  $_ -notlike "*\.git" -and $_ -notlike "*\.git\*" -and $_ -notlike "*\internal\web\dist*"
}
$freed = 0L
$failed = 0
foreach ($path in $unique) {
  $inRepo = $path.StartsWith($root + '\', [System.StringComparison]::OrdinalIgnoreCase)
  $inTemp = $path.StartsWith($tempRoot + '\doriya-', [System.StringComparison]::OrdinalIgnoreCase)
  if (-not ($inRepo -or $inTemp)) {
    Write-Warning "skip (outside allowed roots): $path"
    continue
  }
  if ($inRepo) {
    $tracked = git -C $root ls-files -- $path 2>$null | Select-Object -First 1
    if ($tracked) {
      Write-Warning "skip (contains tracked files): $path"
      continue
    }
  }
  $item = Get-Item -LiteralPath $path -Force
  $bytes = if ($item.PSIsContainer) {
    (Get-ChildItem -LiteralPath $path -Recurse -Force -File -ErrorAction SilentlyContinue | Measure-Object Length -Sum).Sum
  } else { $item.Length }
  if ($null -eq $bytes) { $bytes = 0 }
  $label = '{0,10:N1} MB  {1}' -f ($bytes / 1MB), $path
  if ($DryRun) {
    Write-Output "would remove $label"
    $freed += $bytes
    continue
  }
  try {
    Remove-Item -LiteralPath $path -Recurse -Force
    Write-Output "removed $label"
    $freed += $bytes
  } catch {
    $failed++
    Write-Warning "failed $path : $($_.Exception.Message)"
  }
}

$verb = if ($DryRun) { 'would free' } else { 'freed' }
Write-Output ('{0} {1:N2} GB from {2} item(s); {3} failure(s)' -f $verb, ($freed / 1GB), @($unique).Count, $failed)
if ($failed -gt 0) { exit 1 }
