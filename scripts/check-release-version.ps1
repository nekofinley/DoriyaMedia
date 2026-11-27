[CmdletBinding()]
param(
    # 发布标签：v1.2.3 / windows-v1.2.3 / android-v1.2.3。
    # 留空时只校验各文件之间是否一致（手动构建、未打标签的场景）。
    [string]$Tag = '',
    [ValidateSet('server', 'windows', 'android', 'all')]
    [string]$Platform = 'all',
    [string]$RepoRoot
)

$ErrorActionPreference = 'Stop'

if ([string]::IsNullOrWhiteSpace($RepoRoot)) {
    $RepoRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
} else {
    $RepoRoot = (Resolve-Path -LiteralPath $RepoRoot).Path
}

$errors = New-Object System.Collections.Generic.List[string]
$rows = New-Object System.Collections.Generic.List[object]

function Add-Row([string]$Source, [string]$Value) {
    $rows.Add([pscustomobject]@{ Source = $Source; Version = $Value })
}

function Add-Error([string]$Message) {
    $errors.Add($Message)
}

function Get-FileText([string]$RelativePath) {
    $path = Join-Path $RepoRoot $RelativePath
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
        Add-Error "missing file: $RelativePath"
        return $null
    }
    return Get-Content -LiteralPath $path -Raw
}

$tagVersion = ''
if (-not [string]::IsNullOrWhiteSpace($Tag)) {
    $tagVersion = $Tag -replace '^windows-v', '' -replace '^android-v', '' -replace '^v', ''
    if ($tagVersion -notmatch '^\d+\.\d+\.\d+$') {
        Add-Error "tag '$Tag' does not resolve to a three-part version (got '$tagVersion')"
    }
    if ($Platform -eq 'windows' -and $Tag -notmatch '^windows-v') {
        Add-Error "Windows releases must use the 'windows-v' tag prefix (got '$Tag')"
    }
    if ($Platform -eq 'android' -and $Tag -notmatch '^android-v') {
        Add-Error "Android releases must use the 'android-v' tag prefix (got '$Tag')"
    }
    if ($Platform -eq 'server' -and $Tag -notmatch '^v') {
        Add-Error "server releases must use the 'v' tag prefix (got '$Tag')"
    }
}

$windowsVersion = $null
if ($Platform -in @('windows', 'all')) {
    $conf = Get-FileText 'clients/windows/src-tauri/tauri.conf.json'
    if ($conf) {
        $windowsVersion = ($conf | ConvertFrom-Json).version
        Add-Row 'tauri.conf.json' $windowsVersion
    }

    $cargo = Get-FileText 'clients/windows/src-tauri/Cargo.toml'
    if ($cargo) {
        $packageSection = [regex]::Match($cargo, '(?ms)^\[package\]\s*$(.*?)(?=^\[|\z)')
        $cargoVersion = if ($packageSection.Success) {
            [regex]::Match($packageSection.Groups[1].Value, '(?m)^version\s*=\s*"([^"]+)"').Groups[1].Value
        } else {
            ''
        }
        if (-not $cargoVersion) {
            Add-Error 'Cargo.toml: cannot find [package] version'
        } else {
            Add-Row 'Cargo.toml [package]' $cargoVersion
            if ($windowsVersion -and $cargoVersion -ne $windowsVersion) {
                Add-Error "Cargo.toml version $cargoVersion != tauri.conf.json version $windowsVersion"
            }
        }
    }

    $lock = Get-FileText 'clients/windows/src-tauri/Cargo.lock'
    if ($lock) {
        $lockVersion = [regex]::Match(
            $lock,
            '(?ms)^name = "doriyamedia-windows"\s*\r?\nversion = "([^"]+)"'
        ).Groups[1].Value
        if (-not $lockVersion) {
            Add-Error 'Cargo.lock: cannot find the doriyamedia-windows package entry'
        } else {
            Add-Row 'Cargo.lock' $lockVersion
            if ($windowsVersion -and $lockVersion -ne $windowsVersion) {
                Add-Error "Cargo.lock version $lockVersion != tauri.conf.json version $windowsVersion"
            }
        }
    }
}

$androidVersion = $null
$androidVersionCode = $null
if ($Platform -in @('android', 'all')) {
    $gradle = Get-FileText 'clients/android/build.gradle.kts'
    if ($gradle) {
        # 版本号来自 gradle property（CI 可覆盖）的默认值：
        #   clients/android/build.gradle.kts 是版本号唯一来源。
        $nameBlock = [regex]::Match($gradle, '(?ms)^val clientVersionName\s*=(.*?)(?=^val |^fun |\z)')
        if ($nameBlock.Success) {
            $androidVersion = [regex]::Match($nameBlock.Groups[1].Value, '"(\d+\.\d+\.\d+)"').Groups[1].Value
        }
        $codeBlock = [regex]::Match($gradle, '(?ms)^val clientVersionCode\s*=(.*?)(?=^val |^fun |\z)')
        if ($codeBlock.Success) {
            $androidVersionCode = [regex]::Match($codeBlock.Groups[1].Value, '\?\:\s*(\d+)').Groups[1].Value
        }
        if (-not $androidVersion) {
            Add-Error 'build.gradle.kts: cannot find the clientVersionName default'
        } else {
            Add-Row 'build.gradle.kts versionName' $androidVersion
        }

        if (-not $androidVersionCode) {
            Add-Error 'build.gradle.kts: cannot find the clientVersionCode default'
        } elseif ([int]$androidVersionCode -lt 1) {
            Add-Error "versionCode must be >= 1 (got $androidVersionCode)"
        } else {
            Add-Row 'build.gradle.kts versionCode' $androidVersionCode
        }
    }

    $buildConfigFiles = @(
        'clients/android/app/build.gradle.kts',
        'clients/android/core/network/build.gradle.kts'
    )
    foreach ($relativePath in $buildConfigFiles) {
        $text = Get-FileText $relativePath
        if (-not $text) { continue }
        $buildConfigVersion = [regex]::Match(
            $text,
            'CLIENT_VERSION",\s*"\\"([^"\\]+)\\""'
        ).Groups[1].Value
        if (-not $buildConfigVersion) {
            Add-Error "${relativePath}: cannot find CLIENT_VERSION buildConfigField"
        } elseif ($buildConfigVersion.StartsWith('$')) {
            # 形如 "\"$clientVersionName\""：由根工程版本变量派生，天然一致。
            Add-Row "${relativePath} CLIENT_VERSION" "(derived: $buildConfigVersion)"
        } else {
            Add-Row "${relativePath} CLIENT_VERSION" $buildConfigVersion
            if ($androidVersion -and $buildConfigVersion -ne $androidVersion) {
                Add-Error "${relativePath} CLIENT_VERSION $buildConfigVersion != versionName $androidVersion"
            }
        }
    }

    $apiClient = Get-FileText 'clients/android/core/network/src/main/kotlin/com/doriyamedia/core/network/ApiClient.kt'
    if ($apiClient -and $apiClient -notmatch 'CLIENT_VERSION\s*=\s*requireNotNull\(BuildConfig\.CLIENT_VERSION\)') {
        Add-Error 'ApiClient.kt: CLIENT_VERSION must come from BuildConfig.CLIENT_VERSION'
    }
}

if ($Platform -in @('server', 'all')) {
    # 服务端版本没有源码常量：由 go build -ldflags "-X main.version=<tag>" 注入。
    Add-Row 'server (ldflags main.version)' $(if ($tagVersion) { $tagVersion } else { '<tag only>' })
}

if ($tagVersion -and $windowsVersion -and $Platform -in @('windows', 'all') -and $windowsVersion -ne $tagVersion) {
    Add-Error "tag version $tagVersion != Windows version $windowsVersion"
}
if ($tagVersion -and $androidVersion -and $Platform -in @('android', 'all') -and $androidVersion -ne $tagVersion) {
    Add-Error "tag version $tagVersion != Android versionName $androidVersion"
}

$rows | Format-Table -AutoSize | Out-String -Width 200 | Write-Host

if ($errors.Count -gt 0) {
    foreach ($message in $errors) {
        Write-Error $message -ErrorAction Continue
    }
    exit 1
}

Write-Host 'OK: release version is consistent.'
