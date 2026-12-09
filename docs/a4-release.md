# Android A4 发布与系统门禁

基线：A3 `8d35ee3`（direct-dash 合流、MediaSession/PiP、libmpv 开关管道）。
本文记录 A4 的签名、R8、崩溃脱敏、诊断导出、系统控制器、网络切换、
CI 和发布评估结果。未实际执行的真机/网络项目在“验证状态”中明确标出。

## 1. 签名与版本号

### 配置来源

`clients/android/build.gradle.kts` 是 `versionCode` / `versionName` 的唯一来源，
再把解析结果注入 app 与 `core:network` 的 `BuildConfig.CLIENT_VERSION`；设备
授权和播放能力上报因此不会与 APK 版本漂移。

发布密钥只从 Gradle 属性或环境变量读取：

| Gradle 属性 | 环境变量 | 含义 |
| --- | --- | --- |
| `doriyaReleaseStoreFile` | `DORIYA_RELEASE_STORE_FILE` | keystore 路径 |
| `doriyaReleaseStorePassword` | `DORIYA_RELEASE_STORE_PASSWORD` | keystore 口令 |
| `doriyaReleaseKeyAlias` | `DORIYA_RELEASE_KEY_ALIAS` | key alias |
| `doriyaReleaseKeyPassword` | `DORIYA_RELEASE_KEY_PASSWORD` | key 口令 |
| `doriyaVersionCode` | — | versionCode，默认 `1` |
| `doriyaVersionName` | — | versionName，默认 `0.1.0` |

四项签名材料必须同时存在且 keystore 文件可读，才会创建 `release` signingConfig。
缺任何一项时：

- Gradle 配置阶段输出明确 warning；
- `assembleRelease` 生成 `app-release-unsigned.apk`；
- `bundleRelease` 生成未签名 AAB；
- **不会失败，也不会回退 debug 签名**。

密钥、`keystore.properties`、`*.jks`、`*.keystore` 已加入 `.gitignore`，不得提交。
`doriyaVersionCode` 必须是大于等于 1 的整数；非法值会让配置阶段直接失败，
不会静默回退到 `1`。

### 本地签名与升级验证（2026-11-28）

使用 `.tmp/a4-android/a4-test.jks` 临时自签名证书（RSA 2048，有效期 10000 天，
仅用于本机验证，验证后删除；没有进入仓库或最终产物目录）：

```powershell
Set-Location clients/android
.\gradlew.bat :app:assembleRelease :app:bundleRelease `
  "-PdoriyaReleaseStoreFile=<abs-path>\.tmp\a4-android\a4-test.jks" `
  "-PdoriyaReleaseStorePassword=<temporary-store-secret>" `
  "-PdoriyaReleaseKeyAlias=<temp-alias>" `
  "-PdoriyaReleaseKeyPassword=<temporary-key-secret>" `
  "-PdoriyaVersionCode=1" "-PdoriyaVersionName=0.1.0"
```

结果：

- `apksigner verify --verbose`：APK `Verifies`，APK Signature Scheme v2 `true`，
  1 个 signer；v1/v2 两个测试 APK 均通过。
- `jarsigner -verify`：v1/v2 AAB 均返回 `jar verified`（自签名测试证书会伴随
  PKIX 链警告，属预期）；AAB 使用 JAR 签名，不使用 APK v2 方案。
- `adb install -r` versionCode 1 成功；同签名 versionCode 2 覆盖升级成功。
- 在 versionCode 2 上安装 versionCode 1 被系统拒绝：
  `INSTALL_FAILED_VERSION_DOWNGRADE: Update version code 1 is older than current 2`。

正式发布必须使用同一 applicationId、同一长期签名密钥和递增 versionCode。
Android 不支持降级安装；回滚应发布更高 versionCode 的修复版，并配合服务端
feature flag 急停 direct-http/direct-dash/libmpv，而不是要求用户卸载。

### CI 签名

`.github/workflows/client-android.yml` 的检查 job 名为 `android`：

- JDK：Temurin 17（`actions/setup-java@v5`）；
- SDK：直接使用 `ubuntu-latest` 预装的 Android `sdkmanager`，显式安装
  `platform-tools`、`platforms;android-37.0` 与 `build-tools;36.0.0`；
- PR/main：`lintDebug`、全模块 `testDebugUnitTest`、`assembleDebug`；
- 签名在独立的 `android-release` job，只在 push 到 `main` 时运行，并经过
  `android-release` environment 审批；
- secrets 齐全时执行 `bundleRelease`、`assembleRelease`，并上传
  `app-release.apk`、`app-release.aab`、`mapping.txt`；
- 密钥通过 job 环境变量传入，命令行不出现口令；
- `ANDROID_KEYSTORE_BASE64` 在 runner 临时目录解码，不写入仓库。

需要的 secrets：`ANDROID_KEYSTORE_BASE64`、`ANDROID_KEYSTORE_PASSWORD`、
`ANDROID_KEY_ALIAS`、`ANDROID_KEY_PASSWORD`。任一缺失时只跳过签名/发布步骤，
不会让普通 CI 失败。

### 灰度与更新说明

当前仓库 CI 只负责构建和校验产物，不自动上传 Play Console；灰度在发布平台
手工执行。建议流程：

1. 先进入内部测试/封闭测试轨道，确认安装升级、登录、媒体库和播放主链路；
2. 按 5% → 20% → 50% → 100% 分批放量，每档至少观察 24 小时；
3. 监控 crash-free sessions、ANR、起播失败率、403/410 票据刷新失败率、
   传输回退率和后台播放中断率；
4. 触发阈值时暂停放量，优先用服务器 feature flag 降级，再发布更高
   versionCode 的修复版；Android 不允许降级安装。

每个正式版本必须附带更新说明，至少包含 versionName/versionCode、用户可见
变更、已知问题、服务端兼容 flag 和 mapping 保留位置；不要在更新说明中放入
真实媒体 URL、票据或账号信息。灰度与 Play Console 上传本次均未执行。

## 2. R8 / 资源压缩

release 构建已开启：

```kotlin
isMinifyEnabled = true
isShrinkResources = true
```

`app/proguard-rules.pro` 保留：

- Gson 反射使用的 `StoredSession` 及其字段；
- Gson `TypeToken` 子类与 Signature/Annotation 属性；
- 由系统从 Manifest 实例化的 `PlaybackService`。

release 的 `mapping.txt`、`seeds.txt`、`usage.txt` 位于
`app/build/outputs/mapping/release/`。发布时必须保留对应版本的 mapping，
用于崩溃栈反混淆；不得把 mapping 当作公开调试信息上传。

本机 API 37 x86_64 ATD 已安装并启动 R8 后的 `app-release.apk`：
MainActivity 冷启动 `Status: ok`，进程存活，logcat 未出现
`FATAL EXCEPTION`、`NoClassDefFoundError` 或 `ClassNotFoundException`。

## 3. 崩溃与日志脱敏

崩溃记录只写入应用私有目录，不上传：

```text
files/diagnostics/last-crash.txt
```

记录包含时间、appVersion、Android API、线程名、异常类、脱敏 message 和
脱敏 stack；不包含 token、Cookie、Authorization、Header、完整 URL/query、
ticket、媒体绝对路径或设备指纹。异常写完后仍交给系统默认 handler，
不改变崩溃行为。

脱敏器覆盖：

- `http(s)://`、`rtsp://`、`file://` 和 URL query；
- `Authorization/Cookie/Set-Cookie/X-Api-Key` 整行；
- `access_token/refresh_token/token/ticket_id/secret/device_code/code_verifier`
  等键值；
- JWT、长 hex/base64 token；
- Windows 盘符路径及 `/storage/`、`/sdcard/`、`/mnt/`、`/data/` 路径。

设置页新增“导出脱敏诊断”，通过系统分享面板导出
`ACTION_SEND text/plain`。内容包括 appVersion、Android API、ABI、
存储可用/总量、电量百分比、充电状态、省电模式和最近一次脱敏崩溃记录；
不包含服务器 URL、账号、设备 ID、网络 SSID/IP 或设备型号组合指纹。

## 4. 系统播放控制

### 外部控制器策略

`PlaybackService` 仍为 `exported=true`（MediaSessionService 需要被系统媒体
组件绑定），但 `PlayerViewModel` 创建的 `MediaSession.Callback.onConnect`
只允许：

1. 本应用 UID 或本应用包名；
2. `ControllerInfo.isTrusted` 为真的系统/媒体按钮控制器；
3. 显式系统媒体包白名单：`com.android.systemui`、`com.android.bluetooth`、
   `com.google.android.projection.gearhead`（Android Auto）。

其他第三方控制器返回 `ConnectionResult.reject()`，不暴露播放/暂停/seek 命令。
该策略已由 `MediaControllerPolicyTest` 覆盖。`isTrusted` 的最终判定依赖
Android/Media3 版本，发布前仍应在目标 OEM 上验证蓝牙、Android Auto 和
系统媒体面板。

### 后台、音频焦点、耳机与 PiP

- ExoPlayer 使用 `USAGE_MEDIA/AUDIO_CONTENT_TYPE_MOVIE` 并启用音频焦点；
- `setHandleAudioBecomingNoisy(true)` 在耳机拔出时暂停；
- `MediaSessionService` + 前台通知提供后台生命周期和通知传输控制；
- PiP 声明为 16:9，进入 PiP 后只保留视频画面；
- `PlayerViewModel` 与 `MediaSession` 由进程级 `SinglePlaybackOwner` 持有，
  Compose 页面只附着/分离显示面，不因导航离开、后台或 Activity 旋屏重建而
  释放活跃播放器；返回同一 `fileId` 复用同一个 ExoPlayer 和 MediaSession；
- 切换媒体、退出登录、更换服务器、播放页“停止”，以及未播放时的
  `onTaskRemoved` 会释放播放器和 session；释放前先暂停并提交最终进度，已入队
  的写入继续在 IO scope 排空。播放中的 `onTaskRemoved` 只暂停，保留可恢复的
  session；系统媒体面板/通知栏的显式 `Stop` 命令也走 owner 释放路径，
  不再只做暂停；
- Activity 目的页通过 `rememberSaveable` 恢复，旋屏不会强制回到 Home。

Service 被单独 `stopService`（例如 Activity 重建/前台宿主退出）不会反向释放
仍由 Activity owner 持有的播放器；只有播放 owner 的显式 release、切换、登出、
服务器变更或非播放态任务移除才释放。

API 37 ATD 上已验证：前台媒体通知实际发布、MediaSession controller 暴露
play/pause/媒体项命令、PiP Manifest 能力存在；受信 `MediaController` 实际发送
`stop()` 会进入 owner 释放路径。真机上的 15 分钟后台、锁屏、来电、耳机拔出、
真实 PiP 窗口输入和通知栏按钮尚未执行。

## 5. 网络切换恢复

播放器注册 `ConnectivityManager.registerDefaultNetworkCallback`：

- 注册时已有默认网络，第一个 `onAvailable` 只作为基线，不触发恢复；
- 启动时离线则第一个 `onAvailable` 视为真实恢复机会；
- 只有播放器处于错误状态（`playerError != null` 或 UI `ERROR`）才处理；
  健康播放不会因网络回调被强制刷新票据；
- 保存当前位置，优先调用票据 refresh；refresh 返回同一 transport 时允许
  用新 URL 原地续播；返回下一 transport 时必须符合现有回退图
  （direct-http 可到 server-proxy/server-hls，direct-dash/server-proxy 只能到
  server-hls），并且必须在票据声明的剩余 transport 与本地 feature flag 中；
- refresh 不可用时按现有语义申请新票据并回到保存位置；
- 恢复成功会清空上一票据的传输失败、同传输重试和新票据尝试计数；
- ViewModel 关闭时注销 callback。

明确 HTTP 与解码错误的分流：

- `403`/`410` 允许刷新一次票据并在原位置续播；`416` 立即视为源设置失败，
  不刷新同一 URL；
- 播放中的 `onTaskRemoved` 只暂停，保留可恢复的 session；暂停/空闲时才释放；
- `direct-http`/`direct-dash` 遇到明确解码、容器或格式不支持错误时不刷新
  同一字节流，也不尝试同字节的 `server-proxy`；若 `server_hls_v1_enabled=true`
  且票据剩余传输含 `server-hls`，直接回退 `server-hls`；
- 没有可用 `server-hls` 时零刷新请求，直接给出不可播放/解码失败提示；
- direct-dash 的 404（含缺失音频流）仍按直连失败处理，只允许 HLS 回退。

单元测试覆盖了网络回调基线门控；真实 Wi-Fi/5G、热点、VPN、飞行模式和
运营商切换尚未在设备上执行。

## 6. 字幕菜单

A2/A3 已有字幕菜单：`PlayerScreen` 根据票据字幕和 Media3 实时 text tracks
显示“关闭”和各 VTT 字幕，选择后通过 `PlaybackTrackSelector` 切换。仅
URL 型 VTT 可侧载；URL-less PGS 和嵌入容器的 PGS 不进入 URL 菜单。
A2 的 `PlayerSubtitleMappingTest` 和跨源字幕设备测试仍通过；A4 未新增格式。

外挂字幕 404/410/416、解析失败等会触发字幕自动禁用降级，但不会进入致命错误页：
`PlayerUiState.subtitleNotice` 显示可关闭的固定中文提示
“外挂字幕加载失败，已自动关闭，不影响视频播放”。提示不携带 URL、Header、
Cookie 或 token；每次字幕禁用降级都会展示，用户可关闭，重试/恢复错误会清理
该提示。

## 7. 设备/网络矩阵

| 项目 | 状态 |
| --- | --- |
| API 37 x86_64 ATD | 已做调试测试、R8 release 安装/启动冒烟 |
| Android 9 / 12 / 14 真机 | 未执行 |
| Qualcomm / MediaTek 主流 OEM | 未执行 |
| arm64-v8a | 未执行；正式包必须包含 |
| armeabi-v7a | 未决定；由包体和市场决定 |
| Wi-Fi / 5G / 热点 / VPN 切换 | 未执行（仅实现回调与单测） |
| 30 分钟 direct/HLS、20 次真实 seek、100 ms 音画差 | 未执行（A3 仅合成 loopback） |
| 15 分钟后台、锁屏、来电、耳机拔出 | 未执行 |
| 真实 Bilibili direct-dash 双流 | 未执行 |

本机 lint 与构建结果（2026-12-08）：

| 检查 | 结果 |
| --- | --- |
| `:app:lintDebug` | 0 errors，8 warnings |
| `:app:lintRelease` | 0 errors，7 warnings |
| `testDebugUnitTest` + `:app:testReleaseUnitTest` | 全部通过 |
| `:app:assembleDebug` | 通过 |
| API 37 ATD `:app:connectedDebugAndroidTest` | 12/12 通过 |
| API 37 ATD `:core:player:connectedDebugAndroidTest` | 10/10 通过 |

本机 JVM 单测明细：debug 142/142（app 5、core:player 59、
feature:player 27、core:network 24、core:security 15、feature:library 12），
release 5/5（app 5）。仪器测试明细：app 12/12，其中包含真实
`MediaController.stop()` 释放路径；core/player 10/10。

此前文档记录的 baseline 为 debug 13 / release 15 warnings；上述是本轮实测
最终值。剩余 debug/release warnings 全部是“有更新版本可用”提示，加上
`MediaSessionService` 的预期 `ExportedService` 提示（安全边界由
`MediaControllerPolicy` 控制），没有代码、废弃 API 或资源告警。依赖升级
不在本轮范围，避免未审计的 SDK/运行时变更。

## 8. Play Integrity 与证书固定评估

### Play Integrity

首版不把 Play Integrity 作为硬依赖：

- 设备授权、refresh token 轮换、设备吊销和播放票据已提供主要访问控制；
- Play Integrity 会排除无 GMS/定制 ROM/部分国产设备，需产品确认覆盖面；
- 若后续用于高风险操作，建议只在敏感 API 上做风险信号，失败时降级到
  现有设备授权，而不是完全阻断播放。

### 证书固定

首版不固定 Bilibili/CDN 或动态媒体域名：CDN 证书轮换会导致不可恢复的播放
中断，且 media URL 由服务端票据动态下发。可以评估只对固定 API 域名做
双 pin（当前 + 备份），并设置可远程更新的 pin 集；在完成轮换演练前不启用。
当前传输安全依赖系统 TLS 校验、HTTPS-only DataSource、公网地址限制和
逐流 Header 隔离。

## 9. 发布/回滚清单

1. 确认 `clientVersionName` 与 `android-v*` tag 一致，versionCode 严格递增。
2. 用正式 keystore 构建 `bundleRelease`/`assembleRelease`，保存 APK、AAB、
   mapping 与校验和。
3. `apksigner verify` APK；`jarsigner -verify` AAB；记录证书 SHA-256。
4. 在至少 API 28/31/34 真机安装升级包，验证登录、库、播放、后台、PiP、
   通知、网络切换和崩溃文件不上传。
5. 发布前保留上一版 APK/AAB；出现问题时发更高 versionCode 修复版，并用
   `direct_dash_enabled`、`server_hls_v1_enabled`、`libmpv_fallback_enabled`
   等服务端开关急停，不要求用户卸载降级。
6. 崩溃栈使用对应版本 mapping 反混淆；mapping 不公开。

## 10. 未解决风险

- 真机 OEM 解码器、后台限制和电池优化策略差异仍未验证。
- 外部控制器白名单依赖 `isTrusted`/系统包名，蓝牙和 Android Auto 需要在
  目标设备上回归。
- 网络切换恢复只覆盖播放器错误后的主动恢复；播放中瞬时抖动仍由 Media3
  自身重试，尚未做网络质量/超时指标。
- 后台播放 ownership 只在本机 JVM 单测与 API 37 模拟器仪器测试中验证；
  真机 OEM 的后台限制、锁屏 15 分钟、通知按钮与任务划除行为尚未执行。
- 真机解码器差异尚未覆盖；本轮只用单元测试验证解码错误回退决策，
  没有验证特定容器/编码在目标 OEM 上的实际可播性。
- release APK 体积、R8 mapping 体积和首次启动耗时需要在真机基线测量。
