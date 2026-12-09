# W4 · Windows 客户端发布与更新

本文只覆盖任务卡 W4 的“发布与更新”一半：更新清单、Authenticode 校验、
诊断导出和 CI。媒体键/SMTC、睡眠恢复、DPI、字幕菜单见 `docs/w4-system-integration.md`。

## 1. 选型

**自研签名清单，不引入 Tauri updater 插件。**

| 方案 | 结论 |
| --- | --- |
| `tauri-plugin-updater` | 未采用。它默认要求引入插件依赖 + 额外的 capability/permission 配置，并且把“版本比较 + 下载 + 安装”绑在一起；卡片要求“拒绝低于已批准最低版本”“可撤回清单回滚”“更新中断安全”，这些都需要自定义策略，插件反而要绕开其内置逻辑。 |
| 自研清单 + CNG 验签 | 采用。只依赖已有的 `reqwest` / `windows-sys`，验签走 Windows CNG（`BCryptVerifySignature`），策略完全显式可测。 |

关键取舍：**客户端只下载并校验安装包，不执行、不静默安装**。
`updater::stage_installer` 把文件落到暂存目录后即返回路径，由 UI/用户显式触发安装。
这样即使清单服务器被攻破，攻击者也需要拿到签名私钥才能让客户端替换安装包。

## 2. 更新清单

清单是 UTF-8 JSON，签名是 base64 的 RSA PKCS#1 v1.5 / SHA-256 签名（对**清单原始字节**签名，
不重新序列化）。签名放在同名 `.sig` 旁车文件里。

```json
{
  "schema_version": 1,
  "product": "doriya-windows",
  "channel": "stable",
  "version": "0.2.0",
  "minimum_supported_version": "0.1.0",
  "sequence": 7,
  "published_at": "2026-11-28T00:00:00Z",
  "revoked_versions": ["0.1.5"],
  "installer": {
    "url": "https://download.example.com/doriya/DoriyaMedia-0.2.0.exe",
    "sha256": "<64 位小写 hex>",
    "size": 12345678
  },
  "notes_url": "https://example.com/doriya/0.2.0"
}
```

`revoked_versions` 与 `notes_url` 可省略，其余字段必填。
`#[serde(deny_unknown_fields)]`：出现未知字段直接判为无效清单，避免未来字段被静默忽略。

### 校验规则

| 规则 | 失败错误码 |
| --- | --- |
| 清单/签名大小上限（64 KiB / 1 KiB）、base64 可解码、公钥 blob 合法 | `update_manifest_invalid` |
| RSA 签名与公钥匹配、签名字节与清单字节一致 | `update_signature_invalid` |
| `product`、`channel`、`schema_version` 与客户端一致 | `update_manifest_invalid` |
| `version` / `minimum_supported_version` 为三段数字 | `update_manifest_invalid` |
| 版本低于 `minimum_supported_version` | `update_below_minimum` |
| 版本低于当前版本且当前版本未被 `revoked_versions` 撤销 | `update_downgrade_blocked` |
| `sequence` 不大于本地记录的 `last_sequence`（防重放/回滚到旧清单） | `update_manifest_invalid` |
| 安装包 URL 非 HTTPS（debug 策略下允许 loopback HTTP）、含 userinfo/fragment | `update_insecure_url` |
| 安装包大小不在 1 B – 512 MiB、`sha256` 非 64 位 hex | `update_manifest_invalid` |

`UpdateDecision` 有三种结果：`NoUpdate`（同版本）、`Available { kind: Upgrade }`、
`Available { kind: Rollback }`（仅当当前版本在 `revoked_versions` 里，允许装回更旧的已批准版本）。

### 公钥

编译期用 `option_env!("DORIYA_UPDATE_PUBKEY_B64")` 嵌入，base64 内容是一个 24 字节头 + 指数 + 模数：

```
offset 0  u32 LE  magic = 0x31415352 ("RSA1")
offset 4  u32 LE  key bits
offset 8  u32 LE  exponent len
offset 12 u32 LE  modulus len
offset 16 u32 LE  prime1 len = 0
offset 20 u32 LE  prime2 len = 0
offset 24          exponent (BE)
                   modulus  (BE)
```

公钥缺失或格式非法时，`UpdatePublicKey::from_build()` 返回 `None`，客户端**拒绝一切清单**（失败即关闭），
而不是退化成“不校验”。

## 3. 下载与中断安全

`stage_installer` 的流程：

1. 只接受 `https://`（debug 策略可放行 `http://127.0.0.1`），禁用重定向，300 s 总超时；
2. 写入 `.<文件名>.partial-<pid>-<随机>`；
3. 边写边计数，超过清单 `size` 立刻中止；
4. 校验字节数与 SHA-256；
5. `sync_all()` 后 `rename` 成 `DoriyaMedia-<version>-<sha12>.exe`；
6. 任何一步失败都删除 `.partial-*`，并顺手清理遗留的 partial 文件。

因此进程在下载中途被杀，最多留下一个 `.partial-*`，下次运行会被清掉；
不会出现“文件名看起来是完整安装包、实际是半截文件”的状态。

## 4. 版本与回滚策略

- **单调递增**：`sequence` 必须严格大于本地 `last_sequence`，防止把旧清单重新放回服务器后客户端被降级。
- **最低已批准版本**：`minimum_supported_version` 以下一律 `update_below_minimum`。
- **受控降级**：只有 `revoked_versions` 里列出的当前版本才允许装旧版本，用于“新版本有严重问题”时回滚。
- **撤回清单**：
  1. 生成一份 `sequence` 更大的清单，把故障版本加进 `revoked_versions`，`version` 指向上一个已知良好版本；
  2. 用同一把私钥签 `.sig`；
  3. 把 `latest.json` + `latest.json.sig` 一起替换到下载服务器（先传 sig 再传 json，或整体原子切换）。
  客户端下一次检查就会看到 `Rollback`。
- **完全停更**：直接撤下 `latest.json`（返回 404）。客户端只记录“检查失败”，不会安装任何东西；
  因为清单缺失时没有任何可执行路径。

## 5. Authenticode

- `clients/windows/scripts/sign-release.ps1`：用 `signtool.exe`（PATH 或 Windows SDK 10 内置）
  以 `/fd SHA256 /tr <timestamp> /td SHA256` 签名；PFX 可来自文件或 `-PfxBase64`
  （base64 解码到 `.tmp/w4-release/signing/`，`finally` 里删除）。
- `clients/windows/scripts/verify-release.ps1`：`Get-AuthenticodeSignature`，要求 `Status = Valid`；
  可选 `-ExpectedSignerSha256` 做证书 pin（对 `RawData` 取 SHA-256，不是 thumbprint）；
  可选 `-MpvPath` + `-ExpectedMpvSignerSha256` 对 mpv sidecar 做同样的 pin。
- `clients/windows/scripts/test-signing-flow.ps1`：生成一次性自签名 CodeSigning 证书 → 签名 → 校验 pin →
  断言错误 pin 被拒 → 删除证书。`-AllowUntrustedTestCert` 只允许在测试里接受 `UnknownError`/`NotTrusted`。

**证书不落仓库**：真实 PFX 与口令只放 GitHub secrets（`WINDOWS_SIGNING_PFX_BASE64`、
`WINDOWS_SIGNING_PFX_PASSWORD`）或本机证书存储。签名证书的 SHA-256 pin 建议同时写进
`WINDOWS_SIGNING_SHA256` secret，CI 用它做二次校验。

### 产品运行时校验

- **mpv sidecar**：启动时由 `mpv/runtime.rs` 在同一个只读句柄上先比对
  `DORIYA_W0_MPV_SHA256`（兼容旧的 `DORIYA_MPV_SHA256`），再执行离线 WinTrust
  Authenticode 校验。配置了 `DORIYA_W0_MPV_SIGNER_SHA256` 时，leaf signer 的
  SHA-256 必须与 pin 精确相等，否则以 `mpv_signer_missing|invalid|mismatch`
  拒绝启动；未配置 pin 时保持内容钉扎，并在诊断报告的 `mpv.signature_check`
  标记 `sha256-content-only`（不是“已签名发布者校验”）；pin 格式非法时标记
  `authenticode-pin-invalid` 并拒绝启动 mpv。
- **安装包**：`w4_update_install` 在启动 NSIS 前重新读取暂存文件，重新计算
  SHA-256，并在配置了 `DORIYA_W0_INSTALLER_SIGNER_SHA256`（或兼容名
  `DORIYA_INSTALLER_SIGNER_SHA256`）时再次校验 Authenticode leaf signer。
  校验失败不会调用 `ShellExecuteW`；没有任何静默安装路径。

## 6. 诊断导出

命令：`w4_export_diagnostics`（`clients/windows/src-tauri/src/diagnostics.rs`）。
默认写到 `%LOCALAPPDATA%\DoriyaMedia\windows-client\diagnostics\diagnostics-<unix>-<rand>.json`，
先写临时文件再 rename，上限 256 KiB，返回 `{fileName, bytes, sha256}`。

产品入口在原生客户端的头像菜单 →「应用设置」→「诊断」。任务卡里的 `/settings`
是 Web 管理后台路由（Tauri capability `adminSettings=false`），因此不能把
更新/诊断放进那个页面；原生端使用独立的 `AppSettingsDialog.vue`，UI 只显示
文件名、大小和前 16 位 SHA-256，不显示目录路径。

报告只包含白名单字段：

```
schema_version, generated_at_unix, app_version, os, arch, os_version,
webview2_version, integrity{rid,label},
mpv{configured,version,sha256_prefix,signature_check,isolation,sandbox_rollback},
recent_errors[{at_unix, code}]
```

- `os_version` 取自注册表 `ProductName` / `DisplayVersion` / `CurrentBuild`；
- `webview2_version` 取自 Edge Update 客户端的 `pv`；
- `recent_errors` 是 16 条环形缓冲，只在 `ClientError::new()` 时记录**错误码**，
  只接受小写 ASCII 字母数字/`_`/`-`，最长 64 字节；带空格、引号、URL 标点、非 ASCII 的一律丢弃；
- 连续相同的错误码会去重。
- `mpv.isolation` 只允许 `appcontainer-internet-only`、`job-restricted`、
  `disabled-by-env`（mpv 未配置时为 `not-configured`）。有成功启动记录时报告
  最近一次实际生效的模式；否则报告当前配置策略；
- `mpv.sandbox_rollback` 是布尔值，表示 `DORIYA_MPV_DISABLE_SANDBOX=1`
  回滚是否生效；环境变量值本身不写入报告。

**日志禁区**（与卡片一致）：不含令牌/Cookie/DPAPI blob/完整 URL/原始 Header/媒体绝对路径。
报告结构里根本没有这些字段，写不进去；有测试断言任意输入字符串（含 URL、路径）都不会出现在导出内容里。

## 6.1 更新检查 UI

原生端头像菜单 →「应用设置」→「应用更新」：

1. 打开时调用 `w4_update_status`，只拿 `currentVersion`、`availableVersion`、
   `kind`、`size`、`staged`、`stagedSha256Prefix`、`lastCheckedAt`；
2. 没有编译期 `DORIYA_UPDATE_PUBKEY_B64` / `DORIYA_UPDATE_MANIFEST_URL` 时固定显示
   **「更新未配置」**，不发起网络请求，也不会退化成“不校验清单”；
3. `w4_update_check` 下载 `latest.json` 与同名 `.sig`（文件名后追加 `.sig`，保留
   清单 URL 的 query），禁止重定向、限制 64 KiB/1 KiB、按清单原始字节验签；
4. `w4_update_download` 写入 `%LOCALAPPDATA%\DoriyaMedia\windows-client\updates`，
   通过 `w4-update-progress` 事件回报 `{downloaded,total}`，完成后返回 12 位
   SHA-256 前缀；
5. 「启动安装程序」先弹 `window.confirm`，Rust 端还要求 `confirmed=true`，并在
   `ShellExecuteW` 前做第二次 SHA-256/Authenticode 校验。

清单 URL、query、签名内容、暂存路径都不进入 WebView DTO；`platform/contract.js`
的 `normalizeUpdateStatus` 逐字段重建对象，额外字段直接丢弃。

## 7. CI

`.github/workflows/client-windows.yml`，`windows-latest`：

1. `pnpm install --frozen-lockfile`（webui + clients/windows）；
2. `pnpm --dir webui test` / `pnpm --dir webui build`；
3. `pnpm --dir clients/windows typecheck`（边界检查）与 `pnpm --dir clients/windows test`；
4. `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets --locked -- -D warnings`、
   `cargo test --workspace --locked -- --test-threads=1`；
5. `pnpm --dir clients/windows build:debug`（跑通 NSIS 打包链路）；
6. 签名步骤以 `secrets.WINDOWS_SIGNING_PFX_BASE64` 存在为条件（经 job 级 `env` 中转，
   因为 `secrets` 不能直接出现在 step 的 `if` 里）；
7. tag 构建且有证书时额外生成 `latest.json` / `latest.json.sig` / `latest.pubkey.b64` 作为 artifact，
   由发布流程人工审核后再上传到服务器（不在 CI 里直接覆盖生产清单）。

需要的仓库变量：`WINDOWS_UPDATE_SEQUENCE`（单调递增）、`WINDOWS_UPDATE_BASE_URL`；
可选 `WINDOWS_UPDATE_MINIMUM_VERSION`、`WINDOWS_UPDATE_REVOKED_VERSIONS`。

## 8. 验收命令

```powershell
Set-Location C:\Users\Administrator\DoriyaMedia\clients\windows
pnpm typecheck
pnpm test
Set-Location src-tauri
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked -- --test-threads=1

# 签名/清单端到端（自签名测试证书，运行后自动删除）
..\..\..\scripts\test-update-signing.ps1
..\..\..\clients\windows\scripts\test-signing-flow.ps1
```

`tests/update_manifest_external.rs` 是 `#[ignore]` 的端到端用例外壳，
由 `scripts/test-update-signing.ps1` 注入 `DORIYA_UPDATE_TEST_*` 环境变量后运行。

### 本机实测结果（2026-11-28，Windows 11 x64）

| 命令 | 结果 |
| --- | --- |
| `pnpm typecheck` | OK（边界检查已从“W1 禁止打包”更新为“只允许 NSIS + currentUser”） |
| `pnpm test` | 4/4 |
| `pnpm --dir webui test` | 133/133 |
| `cargo fmt --all -- --check` | OK |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | OK |
| `cargo test --workspace --locked -- --test-threads=1` | 255 passed / 4 ignored（含 4 个真实 mpv opt-in，另 1 个 external manifest test） |
| `scripts/test-update-signing.ps1` | PASS（签名清单接受 + 篡改字节被拒） |
| `clients/windows/scripts/test-signing-flow.ps1` | PASS（签名有效 + 错误 pin 被拒） |
| `pnpm tauri build` | 成功，产出 `DoriyaMedia_0.1.0_x64-setup.exe` |
| `pnpm tauri build --debug` | 成功，产出 debug exe + NSIS 安装包 |

产品接线冒烟（debug exe，直接启动并 `icacls ... /setintegritylevel M`）：

- 登录页「应用设置」显示当前版本 `0.1.0` 与 **「更新未配置」**；
- 点击「导出诊断报告」成功，返回
  `diagnostics-<unix>-<rand>.json / 514 B / f28047d36f107352…`；
- 实际导出 JSON 只含 `app_version`、OS、WebView2、integrity、mpv 和错误码，
  断言不含 `http`、`C:\`、`token`、`cookie`、`Authorization`；
- mpv 未配置时 `mpv.signature_check = "not-configured"`。

> `clients/windows/run-debug.ps1` 在本机 PowerShell 下会在第一条 native stderr
> 输出（`[INFO] process integrity is medium`）处触发 `NativeCommandError` 并退出
> （脚本自身 `$ErrorActionPreference = 'Stop'` + `*>` 重定向）。上面的冒烟改为
> 直接启动 exe 完成；脚本本身未改，留给 W2 修复。

产物：`target/release/doriyamedia-windows.exe` 4.45 MiB（4,670,976 B），
`target/release/bundle/nsis/DoriyaMedia_0.1.0_x64-setup.exe` 1.81 MiB（1,901,951 B，
SHA-256 `6D9E3C0CC2180A48CD0013E15D38A13DDBF283D958096F98D31F457D98514A80`）。

> **构建环境注意（不是产品缺陷）**：Tauri CLI 首次打包会从 GitHub Releases 下载
> `nsis-3.zip` 和 `nsis_tauri_utils.dll`，本机直连会在下载中途被截断
> （`io: unexpected end of file` / `protocol: http response missing version`）。
> 用镜像（如 `https://ghfast.top/<原始 GitHub URL>`，`curl --ssl-no-revoke`）取到官方文件后，
> 按官方 zip 的 SHA-1（`057e83c7d82462ec394af76c87d06733605543d4`，与 CLI 内置值一致）
> 校验，再解压到 `%LOCALAPPDATA%\tauri\NSIS\`，并把 `nsis_tauri_utils.dll`
> 放到 `Plugins\x86-unicode\`（及其 `additional\` 子目录）即可离线打包。
> 该缓存只在用户目录，不写入仓库；CI 的 GitHub runner 可以正常直连，无需此步骤。

## 9. 未验证矩阵

| 项 | 状态 |
| --- | --- |
| Windows 10 22H2 / Windows 11 实机安装、升级、卸载 | 未测（本环境只有一台 Win11 开发机，且不跑 release 安装） |
| 真实 CA 证书签名 + 时间戳 | 未测（无真实证书；自签名流程已跑通） |
| 已签名安装包的 SmartScreen 行为 | 未测 |
| 更新检查的 UI 流程（提示、进度、重启） | 已接入本机「更新未配置」路径并做过 debug 冒烟；带真实签名清单的网络下载与安装未在本机验证 |
| mpv sidecar 的运行时 Authenticode 校验 | 已接线并有单元测试；本机无签名 mpv，未做真实发布者 pin 的 3/3 启动验证 |
| mpv 进程隔离 | 默认 `job-restricted`；AppContainer Internet-only 已用真实 mpv 验证 IPC、令牌与回环阻断，`--wid` 下无可用子窗口（未证实具体 UIPI/内核原因），故未作为生产默认 |
| 断网/超时/磁盘满情况下的下载中断 | 部分覆盖（单元测试覆盖大小/哈希失败与 partial 清理），未做真实断网演练 |
| ARM64 | 明确不支持 |

## 10. 回滚开关

- 撤下 `latest.json` ⇒ 所有客户端停止看到更新（最安全，影响面最小）；
- 发布更高 `sequence` + `revoked_versions` 清单 ⇒ 只回滚受影响的版本；
- 构建时不带 `DORIYA_UPDATE_PUBKEY_B64` ⇒ 客户端拒绝一切清单（编译期总开关）；
- 不设 `DORIYA_UPDATE_MANIFEST_URL` ⇒ UI 固定显示「更新未配置」；
- 移除 `DORIYA_W0_MPV_SIGNER_SHA256` / `DORIYA_W0_INSTALLER_SIGNER_SHA256`
  ⇒ 回到内容哈希钉扎（诊断会标记 `sha256-content-only`），不会静默放行错误签名；
- 设 `DORIYA_MPV_DISABLE_SANDBOX=1` ⇒ 回滚到 `disabled-by-env`，关闭
  AppContainer 和 ActiveProcess 限制；受限句柄列表、身份校验和有界关闭清理仍保留；
- 不设 `DORIYA_MPV_FORCE_APPCONTAINER` ⇒ 生产维持 `job-restricted`；
  该变量只用于严格媒体的 AppContainer 兼容性验证，不是默认路径；
- 运行时遥控开关沿用现有策略：`native_player_enabled`、`direct_http_enabled`、`direct_dash_enabled`。
