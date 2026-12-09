# X1 · 跨客户端 CI、版本与发布

## 1. 分工与路径过滤

三个 CI 入口互不阻塞：

| Workflow | 触发路径 | 内容 |
| --- | --- | --- |
| `.github/workflows/ci.yml` | `cmd/**`、`internal/**`、`protocol/**`、`go.mod`、`go.sum`、`testdata/**`、`scripts/protocolcheck/**`、`scripts/check-protocol.*` | 服务端 `go vet ./...`、`go test ./...`、linux/amd64 编译；独立的 `protocol` job 跑 schema/OpenAPI fixture 校验 |
| `.github/workflows/client-windows.yml` | `clients/windows/**`、`webui/**`、`scripts/check-release-version.ps1` | Tauri 客户端 typecheck/test/fmt/clippy/cargo test/debug 打包；固定 Rust 1.100.0 / Node 22.4.1 / pnpm 9.5.0 |
| `.github/workflows/client-android.yml`（A4 负责，X1 已审阅一致性） | `clients/android/**` | lint / unit test / assemble；固定 JDK 17 + `android-37.0` + `build-tools;36.0.0` |

服务端不再因为客户端改坏而红；反之亦然。协议校验器本身是独立 Go module，
用 `go test` + `go run` 就能在任何平台跑。

### 协议校验的跨平台等价

- Windows 本地：`scripts/check-protocol.ps1`（不变）
- Linux/macOS/CI：`scripts/check-protocol.sh`

两者做的是同一件事：先进 `scripts/protocolcheck` 跑 `go test -mod=readonly -count=1 ./...`，
再 `go run -mod=readonly . -root <repo>`。CI 用 `.sh`，避免依赖 runner 上的 PowerShell 行为差异。

## 2. 标签规则与版本来源

三种产物用不同前缀，永不互相覆盖：

| 产物 | 标签 | 版本来源（唯一事实） | 一致性校验 |
| --- | --- | --- | --- |
| 服务端 | `vX.Y.Z` | git tag，构建时 `-ldflags "-X main.version=<tag>"` 注入（源码里只有 `dev`） | 无源码常量可对；tag 必须三段数字 |
| Windows | `windows-vX.Y.Z` | `clients/windows/src-tauri/tauri.conf.json` 的 `version` | `tauri.conf.json` = `Cargo.toml [package] version` = `Cargo.lock` 中 `doriyamedia-windows` 条目；且等于 tag |
| Android | `android-vX.Y.Z` | `clients/android/build.gradle.kts` 中 `clientVersionName` 的默认值（`doriyaVersionName` 的 fallback） | 默认值 = tag；`app` 与 `core:network` 的 `CLIENT_VERSION` 均由该变量派生；`versionCode` 为正整数 |

`scripts/check-release-version.ps1` 实现上述校验：

```powershell
.\scripts\check-release-version.ps1                              # 只查文件间一致性
.\scripts\check-release-version.ps1 -Tag windows-v0.1.0 -Platform windows
.\scripts\check-release-version.ps1 -Tag android-v0.1.0 -Platform android
```

退出码非 0 表示不一致。`release.yml` 在 Windows/Android 构建前各跑一次，tag 对不上直接失败。

> **发版流程**：先把三个文件里的版本号 bump 到 `X.Y.Z`，提交，再打 `windows-vX.Y.Z` /
> `android-vX.Y.Z` / `vX.Y.Z`。Android 的 `versionCode` 需要手动 +1（每个已发布构建必须严格递增），
> 脚本只能保证它 ≥ 1，无法从 `X.Y.Z` 推导。

## 3. 发布流水线

`.github/workflows/release.yml`：

1. `prepare` 解析 tag → `kind`（server/windows/android）与 `version`；
   手动触发留空 tag 时只构建、不发布。
2. `build`（server，`kind == server`）：沿用原有矩阵（linux amd64/arm64/armv7、windows amd64）、
   打包、SBOM、上传 artifact。**没有重写原有服务端构建逻辑。**
3. `windows`（`kind == windows`）：固定 Node 22.4.1 / pnpm 9.5.0 / Rust 1.100.0，
   `pnpm tauri build` 产出 NSIS 安装包，条件签名，SBOM，上传 artifact。
4. `android`（`kind == android`）：JDK 17 + Android SDK（`platforms;android-37.0`、
   `build-tools;36.0.0`，与 A4 的 client-android.yml 一致），`bundleRelease` + `assembleRelease`，
   条件签名（AGP injected signing），SBOM，上传 artifact。
5. `release`：汇总所有 artifact，生成 `SHA256SUMS`，`gh release create --generate-notes`
   （发布说明用 GitHub 自动生成的 release notes），已存在的 Release 则覆盖上传。

产物清单：

- 服务端：`doriyamedia_<tag>_<platform>.tar.gz|zip` + `sbom-<platform>.cdx.json`
- Windows：`DoriyaMedia_<version>_x64-setup.exe`、`doriyamedia-windows.exe` + `sbom-windows.cdx.json`
- Android：`app-release.apk`、`app-release.aab` + `sbom-android.cdx.json`（R8 混淆映射 `mapping.txt` 单独上传为 `android-mapping-private` workflow artifact，不进入公开 GitHub Release）
- 公共：`SHA256SUMS`

## 4. SBOM 选型

**选用 syft（Anchore），输出 CycloneDX JSON。**

理由：

- 一个工具覆盖 Go 二进制、Cargo/pnpm 锁文件和 Gradle lockfile，三种产物输出统一 CycloneDX JSON 格式；
- CI 只需 `anchore/sbom-action/download-syft@v0` 把二进制放进 PATH，无需在 `clients/android` 引入额外 Gradle 插件；
- 每个发布 job 生成后都会校验 `components | length > 0`，防止空 SBOM 静默通过。

扫描输入（避免直接扫打包后的压缩归档导致空清单）：

- 服务端：交叉编译后的 `doriyamedia` 二进制（含 Go buildinfo）+ `webui/pnpm-lock.yaml`；
- Windows：`clients/windows/src-tauri/Cargo.lock` + `clients/windows/pnpm-lock.yaml` + `webui/pnpm-lock.yaml`；
- Android：CI 通过临时 `--init-script` 导出 `:app` 的 `releaseRuntimeClasspath` 到 `gradle.lockfile`，再交给 `syft` 生成 Maven 依赖清单。

## 5. 签名与 secrets

所有签名步骤都以 secrets 是否存在为条件（`secrets` 不能直接写在 step `if` 里，
所以先映射到 job 级 `env.HAS_*` 再判断）。没有 secrets 时流水线照常产出未签名产物。

| Secret | 用途 |
| --- | --- |
| `WINDOWS_SIGNING_PFX_BASE64` / `WINDOWS_SIGNING_PFX_PASSWORD` | Authenticode 签名安装包 |
| `WINDOWS_SIGNING_SHA256` | 签名证书 pin（SHA-256 of raw cert），用于二次校验 |
| `ANDROID_KEYSTORE_BASE64` / `ANDROID_KEYSTORE_PASSWORD` / `ANDROID_KEY_ALIAS` / `ANDROID_KEY_PASSWORD` | 以 `DORIYA_RELEASE_*` 环境变量传给 Gradle（`build.gradle.kts` 原生支持），不经过 `-P` 命令行，避免 Gradle 错误日志回显 |
| `WINDOWS_UPDATE_*`（仓库变量） | 更新清单序列号/URL 等，非机密 |

私钥只经环境变量传入，落在 `$RUNNER_TEMP`（keystore）或 `.tmp/`（PFX 临时文件），
脚本在 `finally` 里删除。

### 日志禁区

- 不 `echo`/`Write-Host` 任何 secret、keystore 口令、PFX 口令；
- 不打印完整下载 URL 的 query（清单 URL 只出现在发布脚本的参数里，日志只打印文件名）；
- 不打印源站 Cookie/Token、用户媒体 URL；
- `sign-release.ps1` / `publish-windows-update.ps1` 只输出签名状态与证书指纹，不输出密钥材料。

## 6. 验证

### GitHub Actions 实跑（2026-12-08）

在 `nekofinley/DoriyaMedia` 远端已跑通全部 4 个 workflow（Node 24 runner，零 Node 20 deprecation 告警）：

| Workflow | Run ID | 结果 | 关键产出 / 覆盖 |
| --- | --- | --- | --- |
| `ci.yml` | `47884150387` | 通过（1m35s） | 服务端 `go vet` / `go test` / `linux/amd64` 构建 + 协议 fixture 校验 |
| `client-windows.yml` | `47884150394` | 通过（8m51s） | WebUI + Windows 前端 + `fmt`/`clippy`/`cargo test` + debug NSIS 产物 |
| `client-android.yml` | `47889110116` | 通过 | `android`（lint/单测/debug APK，4m45s）+ `android-release`（release APK/AAB，2m40s，无 secret 时按预期跳过签名） |
| `release.yml` (`kind=server`, dry-run) | `47889110645` | 通过 | 4 平台归档 + SBOM（`linux_*` 141 项 / 164 KB，`windows_amd64` 143 项 / 166 KB） |
| `release.yml` (`kind=windows`, dry-run) | `47889116837` | 通过（4m07s） | NSIS 安装包 + `doriyamedia-windows.exe` + SBOM（605 项 / 763 KB） |
| `release.yml` (`kind=android`, dry-run) | `47889123425` | 通过（4m59s） | 未签名 APK/AAB + `mapping.txt` + SBOM（137 项 / 167 KB） |

实跑暴露并修复了两个问题：

1. `android-actions/setup-android@v3` 默认请求已下线的 `tools` 包导致失败；已改为直接使用 `ubuntu-latest` 预装的 `cmdline-tools/latest/bin/sdkmanager`，并将 `setup-java` 升至 `v5`、`setup-gradle` 升至 `v6`。
2. 原 `syft dir:dist` 扫打包后归档只产出 400 B / 1.2 KB 的空 SBOM；已改为按 §4 的依赖输入扫描并强制断言 `components > 0`。

### 本机验证

本机（Windows 11）已执行：

```powershell
.\scripts\check-protocol.ps1            # OK
.\scripts\check-release-version.ps1     # OK（三个平台版本均 0.1.0）
cargo fmt --all -- --check              # OK（clients/windows/src-tauri）
cargo clippy --workspace --all-targets --locked -- -D warnings  # OK
cargo test --workspace --locked -- --test-threads=1             # 236 passed / 2 ignored
git diff --check                        # OK
```

Android 的 `gradlew :app:lintDebug :app:testDebugUnitTest :app:assembleDebug` **未在本机执行**：
A4 agent 正在并行构建 `clients/android`，避免抢占 Gradle 缓存/构建目录；由 client-android.yml 覆盖。

actionlint（`.tmp/x1/bin/actionlint.exe`，验证后删除）对三个 workflow 全部通过：

```powershell
actionlint -no-color ci.yml client-windows.yml client-android.yml release.yml   # exit 0
```

### client-android.yml 审阅（A4 负责）

与 `release.yml` 的 android job 一致：job 名 `android`、JDK 17 temurin、
`platforms;android-37.0` + `build-tools;36.0.0`、`bundleRelease` + `assembleRelease`。
两处已反馈给 A4 的差异：

1. 它的签名步骤用 `-PdoriyaReleaseStorePassword=...` 把口令放在命令行上，
   Gradle 失败时可能回显；建议改用 `DORIYA_RELEASE_*` 环境变量（`release.yml` 已这么做）。
2. `actions/upload-artifact@v4` 与仓库其它 workflow 的 `@v7` 不一致。

## 7. 未验证矩阵与风险

| 项 | 状态 |
| --- | --- |
| 真实 tag 触发三种发布（创建 GitHub Release + `SHA256SUMS` 上传） | 未跑（`workflow_dispatch` 空跑已验证三条构建与 SBOM 路径） |
| Windows 真实证书签名 + 时间戳 | 未跑（无证书；自签名流程已在 W4 验证） |
| Android 真实 keystore 注入签名 | 未跑（无 keystore） |
| `sdkmanager "platforms;android-37.0"` 在 runner 上可用 | 已验证（通过 runner 预装 `sdkmanager` 安装成功） |
| `android-release` environment 审批保护 | 首次运行已自动创建 environment，仍需在仓库设置里配审批人与生产 secrets |
| syft 版本 | 用 `download-syft@v0` 取最新，未 pin 具体版本（可后续改为 `syft-version` 输入） |

## 8. 回滚

- 回滚 workflow：revert 对应 commit；已发布的 Release 资产与 `SHA256SUMS`/SBOM 不删除。
- 关闭签名发布：删除/清空对应 secrets 即可，流水线退回未签名产物。
- 停止客户端分发：撤下更新清单（见 `docs/w4-release.md`），但已发出的直链无法撤回，
  只能靠清单里的 `revoked_versions` 让客户端回滚。
- 服务端发布流程保持原样，出问题可按原流程重发同一 tag 的 Release。
