# 跨端真机、真实片源与发版验收 Runbook

- 适用基线：2026-12-08；contract version 1；Windows/Android 客户端 `0.1.0` 开发线
- 目标：把 `docs/android-windows-client-plan.md` §8–§13、`docs/w4-release.md`、`docs/w4-system-integration.md`、`docs/a4-release.md`、`docs/x1-ci-release.md` 中**尚未在真机/真实环境关闭**的门禁整理为可直接执行的清单
- 原则：没有证据就填 `pending`；不得用模拟器、合成 fixture、HTTP Range 探测或单元测试冒充真机/真实片源结论
- 日志禁区（全篇适用）：不得记录或截图 OpenList Token、Bilibili Cookie、WebDAV Basic、access/refresh token、ticket ID、relay token、完整源 URL/query/fragment、Authorization/Cookie 值、原始 Header 集合、媒体绝对路径

## 0. 执行前准备

### 0.1 环境与磁盘

```powershell
Set-Location C:\Users\Administrator\DoriyaMedia
Get-PSDrive C | Select-Object Used,Free
git status --short
git rev-parse --short HEAD
```

- C 盘可用空间低于 15 GB 时，先按 `AGENTS.md` 运行清理；本 runbook 的所有临时产物放 `.tmp/acceptance-runbook/<日期>-<设备>/`，结束删除。
- 不设置临时 `CARGO_TARGET_DIR`；Windows 构建复用 `clients/windows/src-tauri/target`。
- 不在仓库内下载 runtime、安装包或 zip；真实片源 URL/Cookie 只从进程环境变量或本机密码管理器注入。

### 0.2 记录模板

每个矩阵单元格至少记录：日期、执行人、commit/tag、客户端版本、服务端版本、设备型号/OS/补丁、SoC/GPU/驱动、播放引擎、网络标签、出口地区、样本 ID、transport、结果（`pass|fail|skip|pending`）、失败阶段、脱敏证据路径。

使用 `docs/playback-spikes/RESULTS-TEMPLATE.md` 记录片源/设备/网络结果；证据截图只截播放器 UI、时间轴和状态栏，不截开发者工具请求头或 URL。

## 1. 服务端 + 协议 + E2E 门禁

### 1.1 必跑命令（仓库根目录）

```powershell
Set-Location C:\Users\Administrator\DoriyaMedia
.\scripts\check-protocol.ps1
go vet ./...
go test ./...
.\scripts\device-auth-e2e.ps1
.\scripts\playback-e2e.ps1
git diff --check
```

### 1.2 通过标准

| 命令 | 通过标准 | 备注 |
| --- | --- | --- |
| `check-protocol.ps1` | 先跑 `scripts/protocolcheck` 自测；输出 `protocol check passed`，schemas/fixtures/refs 数量与仓库当前一致（2026-12-08 为 47/61/338） | 任何 schema/fixture/ref 失败即红 |
| `go vet ./...` | 退出码 0，无输出 | |
| `go test ./...` | 所有包 `ok` 或 `no test files`，退出码 0 | 关注 `internal/api`、`internal/media`、`internal/source`、`internal/db` |
| `device-auth-e2e.ps1` | 最后无 `[FAIL]`，进程退出 0；覆盖 start/pending/lookup/CSRF/replay/refresh rotation/device revoke/flag off | 脚本使用临时目录，不碰 `data/cache/hls` |
| `playback-e2e.ps1` | `SUMMARY passed=217 failed=0 skipped=0`（当前基线；允许 ffmpeg 缺失时 HLS 解码段 1 个 skip，但必须记录） | 覆盖 direct/proxy/HLS/direct-dash 签发、Range/HEAD/416/If-Range、Header 剥离、回退、日志脱敏 |
| `git diff --check` | 退出码 0，无 whitespace error | |

### 1.3 补充门禁（发版前）

```powershell
Set-Location .\scripts\protocolcheck
go test -mod=readonly ./... -count=1
Set-Location ..\..
go test -race ./internal/api ./internal/media
```

- race test 必须绿；若本机无 GCC/race 支持，记录为 `blocked`，不能填 pass。
- `check-protocol.sh` 在 Linux CI 必须与 Windows 本地 `.ps1` 等价通过。
- 旧 Web `/api` 手工播放回归尚未执行：在真实浏览器完成一次 302/代理/HLS 播放并记录，作为 S3 回归。

## 2. 真实片源矩阵（S0/S4/S5）

### 2.1 样本与准备

- 样本定义：`protocol/fixtures/media-samples.json`；真实 URL/secret 只从环境变量读取，`source_url` 必须保持 `null`。
- S2 真实 E-AC3 样本仍缺失；未找到前 S2 永远 `pending`，不得用 AAC/FLAC 替代。
- S4 是真实 Bilibili 视频/音频双 URL；S5 是脚本自带 loopback mock，只能证明 Header/Range/重定向语义，不能证明真实片源或播放器。

以下是脱敏脚本片段，`$sample` 需按 manifest 中对应样本对象替换；不要在命令历史或文档里填真实值：

```powershell
$manifest = Get-Content .\protocol\fixtures\media-samples.json -Raw | ConvertFrom-Json
$sample = $manifest.samples | Where-Object id -eq 'S1'
Set-Item -Path "Env:$($sample.secret_ref)" -Value '<runtime source URL>'
Set-Item -Path "Env:$($sample.file_id_env)" -Value '<file id>'
.\scripts\playback-matrix.ps1 -Samples S1 -OutputDirectory .\.tmp\acceptance-runbook\s1-prep
```

```powershell
Set-Location C:\Users\Administrator\DoriyaMedia
.\scripts\playback-matrix.ps1 -DryRun
```

DryRun 必须显示 S1–S5、设备/网络矩阵，且不访问 DNS/TCP/HTTP、不写报告。

### 2.2 OpenList / Bilibili 30 分钟长播

**S1 OpenList MP4（direct-http）**

按 §2.1 从 manifest 读取 `S1.secret_ref` / `S1.file_id_env` 后注入，再执行：

```powershell
.\scripts\playback-matrix.ps1 -Samples S1 -NetworkLabel same-LAN -EgressRegion '<region>' -OutputDirectory .\.tmp\acceptance-runbook\s0-s1
```

**S4 Bilibili 双流（direct-dash）**

```powershell
$manifest = Get-Content .\protocol\fixtures\media-samples.json -Raw | ConvertFrom-Json
$sample = $manifest.samples | Where-Object id -eq 'S4'
Set-Item -Path "Env:$($sample.secret_ref)" -Value '<runtime JSON with video/audio>'
Set-Item -Path "Env:$($sample.file_id_env)" -Value '<file id>'
.\scripts\playback-matrix.ps1 -Samples S4 -NetworkLabel same-LAN -EgressRegion '<region>' -OutputDirectory .\.tmp\acceptance-runbook\s0-s4
```

**通过标准（每个平台/引擎分别记录）：**

- 起播成功，连续播放 ≥30 分钟；期间无黑屏、花屏、音画分离或播放器错误。
- 20 次随机 seek（建议范围覆盖 5%–95%，每次间隔 ≥30 秒）成功率 100%；每次 seek 后 5 秒内恢复播放。
- 音画差 ≤100 ms。测量方法见 §2.3。
- S1 direct-http：服务端 `server_media_bytes` 增量为 0（控制 API、遥测、字幕不计入）；同时确认客户端确实直连源站（不是服务端代理）。
- S4 direct-dash：无 media session；视频/音频各自使用正确 Header；客户端本地合流；`server_media_bytes` 为 0。
- URL 过期/403/410：触发一次 ticket refresh；能续播则记录恢复耗时；不能续播则按回退图进入 server-HLS，不得静默黑屏。

### 2.3 音画差测量方法

任选一种可复核方法，并在报告中写清：

1. **测试片源法**：使用带同步打板/计数器的样本（画面帧号与音频提示音同帧），用高速摄像/屏幕录制逐帧比对；取 3 个时间点（起播后 1 分钟、15 分钟、29 分钟）各测 3 次，报告最大值。
2. **播放器统计法**：在允许的调试构建中读取播放器的音频时钟与当前显示视频帧 PTS（或 mpv `avsync`/Media3 对应统计）的差值；必须记录采样窗口和工具版本，不能只截图时间轴。
3. **外部测量法**：HDMI 采集卡同时录制画面与音频，使用波形/帧对齐工具测量；适用于 Windows 真机。

判定：`|audio_pts - video_pts| ≤ 100 ms` 为通过；100–200 ms 记录为风险；>200 ms 或主观可感知为失败。不得用“看起来同步”代替数值。

### 2.4 出口与 0 server_media_bytes 验证

- 服务端开启固定字段 `media_response` 日志（已有实现）；过滤 `transport=direct-http` / `direct-dash` 的记录，确认 `server_media_bytes=0`。
- 同时在服务端出口抓包或流量计数（按进程/端口）确认 30 分钟内无媒体字节从服务器发往客户端；控制 API 和遥测单独计数。
- 客户端侧用播放器统计/代理日志确认实际连接的 host 是源站/CDN，而不是服务器；但日志不得记录完整 URL。
- 记录网络标签与出口地区：`same-LAN`、`phone-hotspot`、`alternate-public-egress`、`VPN-or-source-proxy` 各至少一次。

### 2.5 S5 负向与回退

```powershell
.\scripts\playback-matrix.ps1 -Samples S5 -NetworkLabel same-LAN -EgressRegion '<region>' -OutputDirectory .\.tmp\acceptance-runbook\s5
```

- 无 Header → 403；正确 Referer + Authorization → 200；正常 Range → 206；非法 Range → 416；过期 → 410；跨源重定向不转发 Authorization/Cookie/Referer。
- S5 结果只证明传输语义；真实播放器 decode/seek/fallback 仍需 S1/S3/S4 真机结果。

## 3. Windows 真机矩阵

### 3.1 构建与基线

```powershell
Set-Location C:\Users\Administrator\DoriyaMedia\clients\windows
pnpm install --frozen-lockfile
pnpm typecheck
pnpm test
Set-Location src-tauri
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked -- --test-threads=1
Set-Location ..
pnpm tauri build --debug
```

通过标准：typecheck/test 0 失败；clippy 0 warning；cargo test 0 failed（真实 mpv opt-in 测试默认 ignored）；debug NSIS 产出。

真实 mpv 冒烟（需要已安装 mpv；可用 `DORIYA_MPV_PATH` 指向绝对路径）：

```powershell
Set-Location C:\Users\Administrator\DoriyaMedia\clients\windows\src-tauri
cargo test --locked real_mpv_end_to_end_loads_subtitle_and_seeks -- --ignored --nocapture
cargo test --locked real_mpv_end_to_end_dual_stream_headers_and_seeks -- --ignored --nocapture
```

两条都必须通过；第二条建议连续 3/3。它们只证明 Header/双流/seek 机制，不替代真实片源。

### 3.2 系统与 DPI 矩阵

| 项目 | 操作 | 通过标准 |
| --- | --- | --- |
| Windows 10 22H2 | 干净机器/VM 安装 debug 或签名包，启动播放 | 主窗口可交互，WebView2 页面加载完成，无空白窗口 |
| Windows 11 当前稳定版 | 同上 | 同上 |
| 单屏 100% | 启动、全屏、窗口 resize 至 640×480 / 1542×931 | native 子窗口与容器几何一致，无黑边/错位 |
| 单屏 150% / 200% | 系统缩放切换后重启/重新登录，播放并全屏 | 画面不模糊、不偏移；surface 重同步 |
| 双屏/混合 DPI | 窗口跨屏、全屏在副屏、拖回主屏 | 控件与画面不分离；全屏在正确 monitor |
| 睡眠/恢复 | 播放中合盖/睡眠 ≥1 分钟，恢复 | 健康播放继续；失败则一次恢复或可操作错误，不循环 refresh |
| 断网/恢复 | 播放中断开网卡/Wi-Fi ≥30 秒再恢复 | 媒体失败时按票据回退一次；健康播放不被误杀 |
| 媒体键/任务栏/SMTC | 播放中按播放/暂停/停止/下一首（如支持） | 状态与 UI 同步；无崩溃；SMTC 不显示 URL/文件 ID |

记录每项的构建 SHA、GPU/驱动、WebView2 版本、系统补丁。打包/签名安装包启动是单独门禁，不能用 `run-debug.ps1` 结果代替。

### 3.3 Authenticode、NSIS 安装/升级/卸载/更新演练

**证书与签名**

```powershell
Set-Location C:\Users\Administrator\DoriyaMedia
.\clients\windows\scripts\test-signing-flow.ps1
.\scripts\test-update-signing.ps1
```

- 两条自签名流程必须 PASS；真实证书另做：用正式 PFX 对 NSIS 安装包执行 `sign-release.ps1`，再用 `verify-release.ps1 -ExpectedSignerSha256 <pin>` 验证 `Status=Valid`、时间戳存在、signer pin 匹配。
- 记录证书 Subject、SHA-256（raw cert）、有效期、时间戳 URL；不得记录 PFX/口令。

**NSIS 安装/升级/卸载**

1. Win10 22H2 与 Win11 各一台干净环境，安装 `DoriyaMedia_<ver>_x64-setup.exe`；确认安装目录、开始菜单、卸载项、首次启动。
2. 安装上一已批准版本，再用新版本覆盖升级；确认用户数据/登录态/设置保留，版本号正确。
3. 卸载：确认程序文件、快捷方式、开机项移除；用户数据按产品策略保留或删除并记录。
4. 签名失败/篡改安装包：客户端必须拒绝启动安装；记录错误码，不执行 `ShellExecuteW`。

**更新清单演练**

- 用 `scripts/publish-windows-update.ps1` 生成 `latest.json` / `.sig` / `.pubkey.b64`；清单 `sequence` 必须大于客户端 `last_sequence`。生产入口在 `.github/workflows/client-windows.yml` 的 tag 构建步骤，上传前必须由发布负责人审核。
- 正常更新：客户端显示可用版本、下载进度、SHA-256 前缀；安装前二次校验 SHA-256 + Authenticode。
- 中断：下载中杀进程/断网；确认 `.partial-*` 被清理，不出现“完整文件名但半截内容”。
- 回滚：发布更高 `sequence` + `revoked_versions` 指向旧版本；客户端显示 `Rollback` 并允许安装已批准旧版。
- 急停：撤下 `latest.json`（404）；客户端只记录检查失败，不安装任何东西。

## 4. Android 真机矩阵

### 4.1 构建与基线

```powershell
Set-Location C:\Users\Administrator\DoriyaMedia\clients\android
.\gradlew.bat :app:lintRelease :app:testReleaseUnitTest :app:bundleRelease :app:assembleRelease
.\gradlew.bat :app:connectedDebugAndroidTest
```

通过标准：lint 0 error；release 单测全绿；AAB/APK 产出；connected tests 全绿（需连接设备/模拟器）。模拟器只做冒烟，不能填真机 decode 结论。

正式签名构建：

```powershell
$env:DORIYA_RELEASE_STORE_FILE = '<abs path to release.jks>'
$env:DORIYA_RELEASE_STORE_PASSWORD = '<from secret manager>'
$env:DORIYA_RELEASE_KEY_ALIAS = '<alias>'
$env:DORIYA_RELEASE_KEY_PASSWORD = '<from secret manager>'
.\gradlew.bat :app:bundleRelease :app:assembleRelease "-PdoriyaVersionCode=<n>" "-PdoriyaVersionName=<x.y.z>"
```

- 用 `apksigner verify --verbose` 验证 APK；`jarsigner -verify` 验证 AAB；记录证书 SHA-256。
- 保存对应版本 `mapping.txt`，不得公开上传。

### 4.2 设备/OS/OEM 矩阵

| 设备 | OS | OEM/SoC | 要求 | 结果 |
| --- | --- | --- | --- | --- |
| 低版本机 | Android 9 / API 28 | 至少一台 Qualcomm 或 MediaTek | arm64-v8a，真实硬件解码 | pending |
| 中间版本机 | Android 12 / API 31 | 同上 | 同上 | pending |
| 高版本机 | Android 14 / API 34 | 同上 | 同上 | pending |
| 国产 OEM | 任一目标版本 | 小米/OPPO/vivo/荣耀等至少一台 | 后台限制/电池优化/通知差异 | pending |

每台记录：型号、Build、ABI、SoC、GPU、解码器、屏幕/DPI、电池优化状态。S1–S5 至少各跑一次；S2 无真实 E-AC3 时保持 pending。

### 4.3 网络矩阵

- Wi-Fi（同 LAN）、5G、手机热点、VPN、飞行模式开关；每种切换至少一次，播放中切且记录恢复耗时/结果。
- 切网后：健康播放不强制刷新；错误态保存位置并 refresh；refresh 返回下一 transport 时必须符合回退图（direct-http → server-proxy/server-hls；direct-dash/server-proxy → server-hls）。
- 断网 ≥30 秒再恢复；记录是否一次恢复、是否循环、是否黑屏。

### 4.4 后台、锁屏、来电、耳机、PiP

| 场景 | 操作 | 通过标准 |
| --- | --- | --- |
| 15 分钟后台 | 播放中按 Home，保持 ≥15 分钟 | 前台服务通知持续；音频不断；返回可控制 |
| 锁屏 | 锁屏 ≥5 分钟 | 播放/通知正常；解锁后状态一致 |
| 来电 | 播放中模拟/真实来电并接听/挂断 | 按音频焦点暂停/恢复；无崩溃 |
| 拔耳机 | 播放中拔有线/断开蓝牙 | `becoming noisy` 暂停；不突然外放 |
| PiP | 进入 PiP、拖动/缩放、返回全屏 | 画面比例 16:9；控件不遮挡；返回状态一致 |
| 通知控制 | 通知播放/暂停/seek | 命令生效；第三方控制器被拒绝 |

### 4.5 蓝牙 / Android Auto

- 连接蓝牙耳机/车机，验证播放/暂停/上一首/下一首/seek 与媒体信息；记录 `isTrusted` 与包名（只记包名，不记设备标识）。
- Android Auto：在支持的车型/桌面单元或 Auto 模拟环境验证浏览/播放/通知；无环境则记 `blocked`，不能填 pass。

### 4.6 keystore 签名与 versionCode 升降级

- 同一 applicationId、同一长期 keystore、`versionCode` 严格递增；`versionName` 与 `android-v*` tag 一致。
- 安装 vN，覆盖安装 vN+1（同签名）成功；尝试安装 vN 到 vN+1 上必须被系统拒绝（`INSTALL_FAILED_VERSION_DOWNGRADE`）。
- 回滚策略：发布更高 versionCode 的修复版 + 服务端 flag 急停；不得要求用户卸载降级。
- 校验 `check-release-version.ps1 -Tag android-vX.Y.Z -Platform android` 通过。

## 5. GitHub 正式发版操作

### 5.1 发版前配置

**Secrets（仓库 Settings → Secrets and variables → Actions）**

| Secret | 用途 | 验证 |
| --- | --- | --- |
| `WINDOWS_SIGNING_PFX_BASE64` | Authenticode PFX（base64） | 本地 `verify-release.ps1` 能验签 |
| `WINDOWS_SIGNING_PFX_PASSWORD` | PFX 口令 | 不打印 |
| `WINDOWS_SIGNING_SHA256` | 证书 raw SHA-256 pin | 与 `verify-release.ps1` 输出一致 |
| `ANDROID_KEYSTORE_BASE64` | release keystore（base64） | `keytool -list` 可读 |
| `ANDROID_KEYSTORE_PASSWORD` | keystore 口令 | 不打印 |
| `ANDROID_KEY_ALIAS` | key alias | 与 keystore 一致 |
| `ANDROID_KEY_PASSWORD` | key 口令 | 不打印 |

**仓库变量**

- `WINDOWS_UPDATE_SEQUENCE`：单调递增，发版前必须大于上一版。
- `WINDOWS_UPDATE_BASE_URL`：HTTPS 下载基址。
- 可选：`WINDOWS_UPDATE_MINIMUM_VERSION`、`WINDOWS_UPDATE_REVOKED_VERSIONS`。

**`android-release` environment**

- Settings → Environments → `android-release`：配置 Required reviewers（至少 1 名发布负责人）、Deployment branches 仅 `main`、Environment secrets 仅生产 keystore。
- 该 job 只在 push `main` 时运行，PR 不使用生产密钥；首次运行若自动创建 environment，必须补审批人后才算完成。

### 5.2 版本号 bump

```powershell
Set-Location C:\Users\Administrator\DoriyaMedia
.\scripts\check-release-version.ps1
```

1. Windows：同步修改 `clients/windows/src-tauri/tauri.conf.json`、`Cargo.toml [package] version`、`Cargo.lock` 中 `doriyamedia-windows` 条目为同一 `X.Y.Z`。
2. Android：修改 `clients/android/build.gradle.kts` 的 `clientVersionName` 默认值与 `clientVersionCode` 默认值；`versionCode` 必须比上一已发布构建大。
3. 服务端：版本由 tag `vX.Y.Z` 注入，源码保持 `dev`；无源码常量需改。
4. 提交版本 bump；确认 `check-release-version.ps1` 输出 `OK`。

### 5.3 打 tag 与触发

```powershell
$version = '<X.Y.Z>'
git tag "v$version"
git tag "windows-v$version"
git tag "android-v$version"
git push origin "v$version" "windows-v$version" "android-v$version"
```

- 三个 tag 触发 `.github/workflows/release.yml`，按前缀选择 kind；不要用同一 tag 覆盖其他产物。
- 先 dry-run：`workflow_dispatch` 留空 tag，分别选 `server`/`windows`/`android`，确认构建、SBOM、artifact 正常。
- 正式 tag 必须指向已通过版本一致性检查的 commit；`release.yml` 会再次运行 `check-release-version.ps1`。

### 5.4 产物核验

**发布核验注意点**

- `release.yml` 已将 Android R8 `mapping.txt` 拆出到独立 workflow artifact（`android-mapping-private`），`release` job 仅下载 `release-*` artifact，确保 `mapping.txt` 不会进入公开 GitHub Release；发版后需从 Actions 界面下载并按版本归档 `android-mapping-private`。
- `release` job 门控要求对应 `kind` 的构建 job（`build` / `windows` / `android`）整体为 `success` 才会发布，避免部分矩阵失败时上传残缺产物。

```powershell
gh release download <tag> --dir .\.tmp\acceptance-runbook\release-<tag>
Set-Location .\.tmp\acceptance-runbook\release-<tag>
Get-FileHash * -Algorithm SHA256 | Format-Table
```

- 对照 `SHA256SUMS` 逐文件核验；任何 mismatch 停止发布。
- 检查 SBOM：`sbom-*.cdx.json` 为 CycloneDX JSON，`components` 非空；服务端约 141–143、Windows 约 605、Android 约 137 项（当前基线，记录实际值）。
- 检查 Android APK/AAB 签名与 mapping；Windows 安装包 Authenticode + 时间戳 + signer pin。
- 从 Release 下载并安装至少一次，完成 §3.3/§4.6 的安装/升级/回滚演练。

### 5.5 紧急回滚

1. **停止分发**：撤下 `latest.json`（Windows 更新）或暂停商店/下载页分发；已发出的直链无法撤回，必须在发布说明中声明。
2. **Windows 回滚**：发布更高 `sequence` 的 `latest.json`，把故障版本加入 `revoked_versions`，`version` 指向上一已知良好版本；用同一私钥签 `.sig`，先传 sig 再原子替换 json。
3. **Android 回滚**：发布更高 `versionCode` 的修复版；Android 不支持降级安装。用 `direct_dash_enabled`、`server_hls_v1_enabled`、`libmpv_fallback_enabled` 等服务端 flag 急停问题路径。
4. **服务端回滚**：按原发布流程重发同一 tag 的 Release，或回退部署到上一已知良好版本；保留已发布的 `SHA256SUMS`/SBOM，不删除证据。
5. **安全事件**：若涉及签名密钥/relay token/凭据泄漏，立即吊销/轮换密钥，关闭相关 feature flag，保留审计日志（脱敏），按安全响应流程处理。

## 6. §13 待产品签字确认决策表

以下 7 项来自 `docs/android-windows-client-plan.md` §13；当前默认实现仅代表工程建议，不等于产品已确认。

| # | 决策 | 当前默认实现/建议 | 待确认项 | 状态 |
| --- | --- | --- | --- | --- |
| 1 | Windows 首发最低系统 | Windows 11 主支持；Windows 10 22H2 兼容支持或明确不支持 | 是否把 Win10 22H2 列为正式支持；最低 WebView2 版本；Win10 支持期限 | 待产品签字 |
| 2 | Android 最低版本 | 先按 Android 9/API 28 做能力矩阵；正式 minSdk 由 SDK/商店要求决定 | minSdk 最终值；是否保留 API 28；是否因 OEM 解码差异提高 | 待产品签字 |
| 3 | Android 发布渠道 | 先内部灰度；GitHub/官网 APK、Google Play、国内商店未定 | 首发渠道与顺序；是否上架国内商店；AAB/APK 分发策略 | 待产品签字 |
| 4 | Windows 分发 libmpv/FFmpeg | 当前 Tauri + mpv sidecar 为技术基线；许可证与分发义务未最终确认 | 是否允许分发含 libmpv/FFmpeg 的安装包；LGPL-only 还是 GPL 构建；源码/许可声明 | 待产品签字 |
| 5 | 首版 WebDAV 直连 | 建议不支持，继续 server-proxy；主账号 Basic 不下发 | 是否允许 WebDAV 直连；若允许，凭据/代理/出口策略 | 待产品签字 |
| 6 | 设备数量/并发流/带宽配额 | 当前无第一版配额实现 | 是否首版就做单用户设备数、并发流、带宽限制；阈值与提示 | 待产品签字 |
| 7 | 用户手动导出脱敏诊断包 | Windows 已实现固定字段诊断导出；Android 已实现脱敏分享 | 是否允许用户导出；字段白名单；是否允许附带自由文本（建议禁止） | 待产品签字 |

## 7. 未测矩阵摘要（截至 2026-12-08）

| 类别 | 仍未关闭 |
| --- | --- |
| 服务端/协议 | 真实 tag 创建 GitHub Release；真实 OpenList/Bilibili 30 分钟 direct；真实 HLS 解码；旧 Web 手工播放回归 |
| Windows | Win10 22H2 实机；双屏/150%/200% DPI；真实睡眠/断网/媒体键；真实 CA 签名 + SmartScreen；NSIS 安装/升级/卸载；真实签名 manifest 网络更新；mpv 进程级出网限制 |
| Android | Android 9/12/14 真机；国产 OEM；arm64-v8a 硬件解码；Wi-Fi/5G/热点/VPN；15 分钟后台/锁屏/来电/拔耳机/PiP；蓝牙/Android Auto；真实 keystore 发布；真实 Bilibili 双流 |
| 产品 | §13 七项决策未签字；产品 local-relay 未实施（见 ADR 0004） |

只有对应证据齐备后，才能把 `docs/android-windows-client-plan.md` 的 S0/S4/S5/W0–W4/A0–A4/X1 从“实现完成、验收未关闭”改为关闭。
