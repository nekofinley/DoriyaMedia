# ADR 0004: 产品 local-relay 的定位与安全边界

- Status: **Proposed**
- Date: 2026-12-08
- Deciders: 产品、服务端/协议、Windows、Android、安全评审
- Scope: 是否有必要把 `local-relay` 变成正式播放路径，以及若启用时必须满足的协议、安全和回退契约
- Supersedes: none
- Related: `docs/adr/0001-native-client-auth-and-ticket-boundaries.md` §6、`docs/android-windows-client-plan.md` §4/§8 S5/W3/§10.3/§11–§13、`protocol/README.md`、`protocol/openapi.yaml`

## 1. 决策摘要

**当前不实施产品 `local-relay`。** v1 继续以 `direct-http` + `direct-dash` 的逐流 Header 注入作为直连基线；`local_relay_enabled` 只作为发现 flag，默认 `false`，不得被客户端解释成“服务端已提供中继”或“可以直接走 127.0.0.1 代理”。

只有在真实播放内核与真实片源的实测满足本 ADR §3 至少一条硬性触发条件，并且 §5 的全部安全契约、§6 的失败回退、§7 的威胁模型与验收门禁都已实现时，才允许将本 ADR 从 `Proposed` 改为 `Accepted` 并实施。仅因“代码里已经有 loopback 探针”或“有 `local_relay_enabled` 字段”不构成实施理由。

**推荐的目标形态：客户端内部适配器，复用现有 `direct-http` / `direct-dash` 票据，不新增服务端 transport。** 服务端仍只签发当前四种 transport；客户端在本地把已获授权的 URL、逐流 Header 和刷新结果转换成播放器可消费的 loopback URL。这样不改变 OpenAPI/Schema 的 transport 枚举，不需要新增 `/api/v1` 中继端点，也不改变服务端授权模型。若未来确需统一应用层重定向、DNS pin 或服务端集中策略而必须新增 transport，则应另立协议版本/ADR，不与本 ADR 混用。

## 2. 背景：当前已落地的直连事实

### 2.1 v1 已有逐流 Header 注入

- `direct-http` 只允许一个 HTTPS `muxed` 流，Header 仅限 `Referer`、`Origin`、`User-Agent`、`Accept`、`Accept-Language`，且由固定 DTO 而非任意 map 序列化。见 `protocol/schemas/stream-headers.schema.json`、`protocol/schemas/transport-direct-http.schema.json`。
- `direct-dash` 只允许恰好一条 `video` 和一条 `audio` 的 HTTPS `video/mp4` / `audio/mp4` 流，每条流各自带允许的 Header；它不创建 media session。见 `protocol/schemas/transport-direct-dash.schema.json`、`protocol/schemas/direct-dash-stream.schema.json`。
- Windows 产品客户端已经实现按流注入：先设置视频 Header 并 `loadfile`，等 `file-loaded` 后设置音频 Header 并 `audio-add`，并验证了 20 次 seek 期间视频/音频 Header 不串用（`docs/w3-direct-dash.md` §2）。这不是“只能靠中继才能带 Header”的状态。
- Android 产品客户端已经实现逐流 Header/MediaItem 容器提示、同源重定向保留 Header、跨源 socket 前 fail-closed、Cookie/系统代理隔离（`docs/android-windows-client-plan.md` §0 A0，`docs/adr/0003-android-player-engine.md`）。
- 服务端在签发阶段会验证 URL、MIME、角色、Header 白名单和能力门控；非法 Header 使整个候选不可用并原子回退，而不是把危险值先交给客户端（见 `internal/api/playback_ticket_handlers.go` 的 `issueV1PlaybackTransport` 与 `docs/android-windows-client-plan.md` §0 S5）。

因此，“直连带 Header”不是未来能力，而是当前 v1 的已实现能力。`local-relay` 只能在它**不能覆盖**的真实场景中立项，不能重复实现已有路径。

### 2.2 刷新与回退已有明确边界

- 播放决策票绝对 TTL 为 5 分钟，transport claim 为 30 秒；server-proxy/server-hls 的 media session 为 15 分钟 idle、6 小时 absolute TTL（`docs/android-windows-client-plan.md` §8 S4）。
- 客户端在 direct 失败或播放中媒体失败时可以保留 ticket identity 调用一次 refresh；只有 refresh 返回票据声明的下一个已启用服务端 transport 才会继续，`direct-dash` 只允许回退到 `server-hls`，不能回退 `server-proxy`（`docs/w3-direct-dash.md` §3）。
- `direct-http` / `direct-dash` 的源 URL 一旦交付就不可实时吊销；`source_expires_at` 当前服务端不填充，客户端不能依赖它（`protocol/README.md` §Playback Ticket、ADR 0001 §4.8）。

这意味着“URL 过期后无感续播”目前是客户端 refresh + 重新打开的组合问题，而不是单纯把 URL 换成 loopback 就能解决。中继若要刷新 URL，必须自己持有可刷新的票据状态，并保证旧 URL 不被继续使用；这属于新增的客户端会话状态机，必须单独评审。

### 2.3 两个探针的证据等级

| 探针 | 已证明 | 不能证明 |
| --- | --- | --- |
| `spikes/windows-player/winui-libvlcsharp/tools/DoriyaMedia.WinUISpike.LoopbackRelayProbe` | 127.0.0.1 随机端口、256-bit capability、常量时间比较、精确 origin/path/role、GET/HEAD/Range/206/416、Header 剥离、公网 DNS/IP connect-time pin、跨源重定向 fail-closed、超时与审计脱敏；94/94 tests | 未接入 WinUI/LibVLC；不是产品 transport；不解析 ticket、不做 URL 刷新、不处理 DASH/HLS 子资源、不支持多 origin 子流；没有真实片源和真机矩阵 |
| `spikes/windows-player/tauri-mpv/` 的 W0 egress guard | 127.0.0.1 + `SO_EXCLUSIVEADDRUSE`、单播放会话精确 HTTPS CONNECT authority、DNS single-flight/pin、Windows TCP owner PID + 创建时间匹配、连接上限与超时；真实 mpv 公网 HTTPS 3/3 | 使用 PID 而非 token；只做 CONNECT 隧道，relay 自身不注入 Header；隧道后不检查 TLS SNI/Host/path/method/Header；不支持跨 origin 子资源或 URL 刷新；不是进程级 egress fail-closed；不能作为产品安全门禁 |

WinUI 探针的测试数量与能力列表可复核于 `tests/DoriyaMedia.WinUISpike.LoopbackRelayProbe.Tests/`；Tauri guard 的边界见 `src-tauri/src/player/relay.rs`、`docs/adr/0002-windows-player-engine.md` §4.1。两者都明确标注“不是产品 local-relay”。

## 3. 实施准入与中止条件

### 3.1 硬性实测触发条件（至少满足一条）

以下条件必须是**目标平台 + 目标播放内核 + 真实片源**的可复现结果，不能由合成 fixture、HTTP 探测或单元测试替代：

1. **播放内核无法逐流注入 Header。** 例如某候选内核只能对整个进程设置一组 Header，或在 `audio-add`/轨道切换后丢失某条流的 Header；已用真实 Bilibili/OpenList 源证明 `direct-http` 或 `direct-dash` 无法在不降级的情况下播放。
2. **长播 URL 刷新无法无感续播。** 真实 CDN/OpenList 签名在 30 分钟播放内过期，现有 ticket refresh + 播放器重开会造成可见中断、黑屏或无法回到原位置；且服务端已确认不能通过延长 TTL、刷新下发或客户端 seek 恢复解决。
3. **必须统一应用层重定向 / DNS pin 边界。** 真实源存在跨 origin 重定向、CDN 多 origin 子资源或 DNS rebinding 风险，逐流 Header 注入无法在播放器内部安全表达；同时服务端 `server-proxy`/`server-hls` 因带宽、延迟或兼容性不可接受。
4. **安全评审要求把源站访问收敛到单一受控出口。** 例如产品决定禁止播放器直接持有源 URL，要求所有源站请求经过客户端内的统一策略层；该要求必须由安全/合规书面提出，而不是工程偏好。

仅“实现起来更统一”“以后可能有用”“Android 上也许能少写代码”不构成触发条件。若 30 分钟真实长播、20 次 seek 和音画差已能在现有直连路径通过，默认**不实施**。

### 3.2 中止条件

- 任一 §5 安全契约无法实现或有未关闭的高危绕过；
- 真实源上中继引入的额外延迟导致起播/seek 超出客户端门禁，或 30 分钟播放出现不可接受的中断；
- 中继需要持有 OpenList Token、Bilibili Cookie、WebDAV Basic 或 refresh token 才能工作；
- 中继无法在 `local_relay_enabled=false` 时可靠关闭 listener 并清理目标/capability；
- 无法证明本机其他进程不能复用 capability 或把 listener 当开放代理；
- 需要新增服务端 transport 但未完成协议版本/兼容矩阵与安全评审。

出现上述情况时，回到 `direct-http`/`direct-dash` + `server-proxy`/`server-hls` 的现有路径，不以“更多隐藏重试”掩盖问题。

## 4. 架构定位对比

### 4.1 方案 A：客户端内部适配器，复用现有票据（推荐）

**形态：** 服务端仍签发 `direct-http` 或 `direct-dash`；客户端在进程内启动一个只监听 `127.0.0.1` 的 relay，把已授权的源 URL、逐流 Header 和 transport 绑定到本地 session。播放器只看到 loopback URL，relay 在出站时注入 Header、执行 DNS/IP pin 和 Range 校验。

**优点：**

- 不改变 `PlaybackTransportKind` 枚举和 OpenAPI；`local_relay_enabled` 仍只是客户端能力/部署提示，不需要新增 `local-relay` 字段。
- 复用现有 ticket、device policy、feature flag、refresh、fallback 和撤销边界；服务端不需要理解“本机中继”。
- Windows/Android 可以各自实现适合本机播放器的 adapter，不影响服务端兼容矩阵。
- 可以逐步灰度：先只对某个内核/某类源启用，其他路径保持直连。

**缺点/代价：**

- 客户端要承担 listener 生命周期、token、Host/path、DNS pin、超时、连接上限和日志脱敏的全部安全责任。
- 服务端无法直接观察 relay 的内部行为；只能通过客户端遥测和本地验收证明。
- 若未来需要服务端统一重定向/DNS 策略，适配器模式不能替代服务端策略，仍需另立方案。

**协议影响：** 无 OpenAPI/Schema 变更；不新增 transport；`local_relay_enabled` 可以作为“该构建支持本地适配器”的发现 flag，但客户端不得在 flag 为 false 时启动 listener。

### 4.2 方案 B：新增服务端 transport 签发

**形态：** 服务端新增 `local-relay` transport，返回一个由服务端生成/签名的 relay 描述（目标、能力、过期时间等），客户端按该描述建立本地 listener。

**优点：**

- 服务端可以统一决定哪些源允许中继、哪些 origin/path 被允许，以及 relay 的 TTL。
- 未来若要做集中 DNS pin、统一重定向策略或多端一致行为，协议表达更直接。
- 可以把 relay 能力纳入服务端 feature flag、设备策略和审计。

**缺点/代价：**

- 必须修改 `protocol/openapi.yaml`、`playback-transport-kind.schema.json`、`transport.schema.json`、fixtures、Kotlin/Rust/TS DTO 和所有兼容测试；contract version 1 的封闭枚举会被破坏，需要版本化或 additive 兼容策略。
- 服务端签发的内容仍要在客户端落地为 listener；服务端无法替客户端完成本机 Host/token/PID 绑定，安全责任并不会消失。
- 增加服务端状态和客户端解析分支，回退图、`remaining_transports`、refresh 语义都要重新定义。
- 若只是复用现有 direct 票据，新增 transport 是重复授权面，容易让“服务端已授权”被误解为“本机任意进程可用”。

**结论：** 当前不推荐方案 B。只有在 §3.1 第 3/4 条成为硬需求，且安全评审明确要求服务端集中策略时才重新评估；届时必须新开协议版本/ADR，不能在本 ADR 中偷偷扩展 v1 枚举。

### 4.3 与 `local_relay_enabled` 的关系

- 当前 `protocol/README.md`、`protocol/openapi.yaml`、`meta.schema.json` 均把 `local_relay_enabled` 定义为 discovery-only；它不启用任何 path 或 transport。
- 本 ADR 推荐方案 A 后，该 flag 的语义应保持“服务端声明允许客户端尝试本地适配器”，而不是“服务端已提供中继”。客户端只有在 flag=true、ticket transport 为 direct、且本地安全能力自检通过时才可启动 listener。
- flag=false 必须是硬急停：不创建 listener，已有 listener 立即关闭端口并清空内存目标/capability；不得仅停止新请求而保留旧隧道。

## 5. 强制安全契约

以下条目严格对齐 `docs/android-windows-client-plan.md` §10.3 与 ADR 0001 §6；任何一条不满足都不得启用。

### 5.1 监听与寻址

- 只监听 IPv4 `127.0.0.1`，端口使用 `0` 由内核分配；禁止 `0.0.0.0`、LAN 地址、IPv6 通配或固定端口。
- 启动后必须确认实际绑定地址为 `127.0.0.1` 且端口非 0；失败立即退出。
- `Host` 必须精确等于本次 listener 的 `127.0.0.1:<实际端口>`；拒绝 `localhost`、其他 loopback 别名、带用户信息或 DNS rebinding 风格的 Host。
- 入站只接受无 query、无 fragment 的固定路径；拒绝任意 target URL、CONNECT、绝对 URI 和代理语义。
- 播放结束、ticket/session 过期、应用退出或 `local_relay_enabled=false` 时立即关闭 listener，并清空目标、Header、capability 和缓存。

### 5.2 每会话一次性高熵认证 token

- 每个 relay 会话生成独立 256-bit 随机 token（base64url 43 字符），不得使用 access/refresh token、Cookie、Authorization、源站凭据、ticket ID 或可预测 ID。
- token 必须用常量时间比较；长度/字符集不符直接拒绝，不做前缀匹配或模糊匹配。
- bootstrap token 只能绑定一个目标/transport/purpose，首次成功建立会话后再次用作 bootstrap 必须失败；后续 Range/子资源请求由同一内存 session 授权，不等于重复使用 bootstrap。
- **绝不依赖仅 PID。** PID 只能作为额外的所有权信号（例如 Windows W0 guard），不能替代 token；同用户其他进程、PID 复用、句柄复制和调试注入都不得仅凭 PID 获得媒体访问。
- token 不得写入应用日志、代理日志、崩溃报告、诊断包或 WebView DTO；若播放器无法通过 IPC 设置 Header，token 出现在 loopback URL 时必须在所有日志中脱敏。

### 5.3 精确 origin/host/path 白名单

- 目标必须由 ticket 预绑定；客户端只能选择 ticket 中的 target/stream/role，禁止请求参数携带任意 URL、Host 或 CONNECT 目标。
- 精确允许 scheme（默认只允许 HTTPS；HTTP 仅限明确的 loopback fixture 且 release 构建禁用）、host、port 和必要的 path/query hash；不得使用通配符后缀或“同 registrable domain 即可”。
- 只服务媒体所需的 GET/HEAD（及 Range）；拒绝 POST/PUT/CONNECT/TRACE 等。`direct-dash` 的 video/audio 两条流必须有独立 route 和独立 Header，不能串用。
- 跨源重定向：目标 origin 必须已在 ticket 允许列表中，否则拒绝；不得运行时“跟随到哪算哪”。若允许同源重定向，必须剥除所有入站敏感 Header，并重新执行 origin/Host/path 校验。
- 入站 `Cookie`、`Authorization`、`Proxy-Authorization` 一律剥离，不转发；只注入 ticket 允许的无秘密 Header。上游 `Set-Cookie`、`WWW-Authenticate`、`Location`、`X-Source-*` 等不得反射给播放器。

### 5.4 connect-time 公网 DNS/IP pin

- 每次建立上游连接时解析 DNS，并在 connect 前过滤；只连接通过校验的数字地址，连接后校验 `peer_addr()` 与 pin 一致。
- 拒绝 RFC1918（10/8、172.16/12、192.168/16）、loopback（127/8、::1）、link-local（169.254/16、fe80::/10）、CGNAT（100.64/10）、ULA（fc00::/7）、组播/保留/文档地址，以及 metadata 地址。
- 显式拒绝 NAT64 转换地址：`64:ff9b::/96`、`64:ff9b:1::/48`，以及 IPv4-mapped IPv6（`::ffff:0:0/96`）中内嵌私网/保留地址的情况；不得因为“看起来是公网 IPv6”而放行。
- 拒绝公私混合答案（任一解析结果为私网/保留即整体失败）；DNS 解析失败、超时或答案为空时 fail-closed，不回退直连。
- pin 只在当前会话内有效；新播放/refresh 必须重新解析，不能把旧 pin 跨会话复用。

### 5.5 Range / 206 / 416 严格校验

- 只接受单个前向字节范围（含开放区间），拒绝多段、后缀、倒序、重复 Range 和畸形 OWS；具体语法与 v1 server-proxy 保持一致。上游 `206` 的 `Content-Range` 起点必须等于请求起点，末尾不得越过请求末尾或源总长度；`206` 的 body 长度必须等于该范围声明的长度。
- 上游返回 206 时必须校验 `Content-Range` 与请求范围一致、长度正确、未越界；畸形/越界/缺失关键字段映射为 502，不得把坏字节透传给播放器。
- 上游忽略 Range 返回 200 时，只能按请求范围安全切片并返回 206；不得把完整 200 冒充 206。
- `416` 必须保留正确的 `Content-Range: bytes */<length>`（HTTP 中的 `*` 表示未满足的范围，不是通配符）且 body 为空；HEAD 不返回 body。
- 响应只回传媒体所需 Header（`Accept-Ranges`、`Cache-Control`、`Content-Length`、`Content-Range`、`Content-Type`、`ETag`、`Expires`、`Last-Modified`、`Vary` 等），并加 `X-Content-Type-Options: nosniff`。

### 5.6 超时、连接数与资源上限

- 建立上游连接、等待响应头、读取响应体分别设置超时；body 使用 idle timeout，不设会截断长媒体的整请求总超时。
- 限制并发连接数、每播放连接总数、请求头大小、Header 数量、Range/If-Range 长度和响应体转发缓冲；拒绝超限请求，不静默排队到无限。
- 入站请求体上限为 0（GET/HEAD 不接受 body）；拒绝 chunked/Transfer-Encoding 等异常。
- listener 停止时有界等待，超时后强制关闭；不得留下半开隧道。

### 5.7 零凭据 / 零完整 URL 日志禁区

允许记录：事件类别、method、role、outcome、HTTP 状态、字节数、耗时、transport。

禁止记录：token、ticket ID、完整源 URL、query、fragment、Authorization、Cookie、Proxy-Authorization、Referer/UA 原始值、源站响应头集合、媒体绝对路径、播放器命令行中的 URL。

审计 sink 失败不得改变媒体响应行为；但审计内容本身必须经过固定字段白名单，不能把异常对象或请求 dump 写进去。

## 6. 失败回退与回滚设计

### 6.1 急停与监听器关闭

- `local_relay_enabled=false`：不创建新 listener；已有 listener 立即关闭端口，清空 session/target/Header/capability，拒绝所有在途新请求，并让播放器回到服务端兜底。
- 客户端本地安全自检失败（绑定地址不是 127.0.0.1、token 生成失败、Host 校验失败、DNS pin 失败）时，不得“降级为直连”静默绕过；应按 transport 失败处理并进入服务端回退。
- 应用崩溃/退出时由 OS 回收端口；正常退出必须显式关闭并清理，不能依赖下次启动覆盖。

### 6.2 回退顺序

产品中继是客户端适配层，不是额外内容来源。其失败路径必须服从现有票据顺序：

```text
local-relay(direct-http 适配)
  -> 同 ticket refresh 一次
  -> server-proxy（若票据允许且 server_proxy_v1_enabled=true）
  -> server-hls（仅 server_hls_v1_enabled=true）
  -> unsupported（显示可操作原因）

local-relay(direct-dash 适配)
  -> 同 ticket refresh 一次
  -> server-hls（仅 server_hls_v1_enabled=true）
  -> unsupported
```

`direct-dash` 不能回退 `server-proxy`；`server-hls` 关闭时不能伪造 HLS 候选。回退必须使用服务端返回的 `remaining_transports` 和本地 feature flag 的交集，不能客户端自行猜测。

### 6.3 单会话重试上限

- 同一次播放会话对同一 transport 最多重试一次；refresh 最多一次。
- 416 属于 Range 语义错误，记录后回退，不无限重试。
- 403/410 优先 refresh；refresh 返回终态（`expired`/`revoked`/`exhausted`/`unsupported`）时停止，不循环申请新 ticket。
- 中继启动失败、认证失败、Host/origin 校验失败属于不可重试的安全失败，直接回退，不重复绑定同一 token。
- 任何回退都要记录固定错误码/阶段，不记录 URL/Header/token。

## 7. 威胁模型与验收门禁

### 7.1 威胁模型

| 威胁 | 攻击方式 | 必须的防线 |
| --- | --- | --- |
| 开放代理 | 本机/局域网进程把 relay 当通用 HTTP 代理 | 只绑定 127.0.0.1；固定 path/role；拒绝 CONNECT/绝对 URI/任意 target；Host 精确校验 |
| SSRF | 通过 ticket/参数诱导 relay 访问内网、metadata、localhost 服务 | ticket 预绑定 origin；connect-time 公网 IP 过滤；拒绝 RFC1918/ULA/CGNAT/link-local/loopback/NAT64；DNS pin |
| DNS rebinding | 首次解析公网，连接时换成私网；或 Host 头指向其他服务 | 每次连接解析并 pin 数字地址；校验 peer_addr；Host 必须等于 listener；拒绝混合答案 |
| 本机其他进程盗用 | 同用户进程扫描端口、猜 token、复用 PID | 256-bit 一次性 token + 常量时间比较；不依赖 PID；token 不落日志；session 绑定 target/role；完成后立即失效 |
| 凭证泄漏 | Header/URL/token 进入日志、诊断、崩溃报告 | 固定字段审计；零完整 URL/Header/token 日志；入站 Cookie/Authorization 剥离；响应敏感头不反射 |
| 跨源重定向泄漏 | 源站 302 到第三方并携带 Referer/UA/Authorization | 只允许 ticket 预列 origin；否则拒绝；同源重定向也剥除敏感 Header 并重新校验 |
| Range 走私/越界 | 畸形 206、Content-Range 不匹配、多段 Range | 严格单段解析；206/416 校验；坏上游映射 502；HEAD bodyless |
| 资源耗尽 | 大量连接/慢速读取/超大 Header | 连接数、Header 大小、超时、body idle timeout、请求体为 0 |

明确不在本 ADR 范围内的：内核失陷、同用户调试/注入、handle 复制、恶意播放器主动读取本机其他端口。这些不能作为“token 可以省掉”的理由；若产品要求防住它们，需要 WFP/AppContainer/进程级防火墙等等价隔离，并另立安全评审。

### 7.2 验收门禁（全部通过才可启用）

**自动化安全测试**

- 监听地址/随机端口：只出现 `127.0.0.1`，端口非 0；`SO_EXCLUSIVEADDRUSE` 或等价防抢注。
- token：每会话独立 256-bit 随机值、常量时间比较；错误/缺失/过期/重复 bootstrap 全部拒绝；日志不含 token。
- Host/path：`localhost`、其他端口、带 query/fragment、绝对 URI、CONNECT、POST 全部拒绝；拒绝路径不联系上游。
- origin：未列入 ticket 的 origin、跨源重定向、私网/loopback/ULA/CGNAT/NAT64/IPv4-mapped 私网全部拒绝；混合 DNS 答案整体失败。
- Header：入站 Cookie/Authorization/Proxy-Authorization 不出现于上游；只注入白名单；跨流 Header 不串用；响应 Set-Cookie/Location/WWW-Authenticate 不反射。
- Range：GET/HEAD、`bytes=0-0`、开放区间、206 精确字节、416 精确 `Content-Range`、上游忽略 Range 的安全切片、畸形 206 → 502。
- 超时/上限：响应头超时、body idle 超时、连接数上限、Header 超限、请求体拒绝；停止后无在途隧道。
- 审计：成功/失败路径均不包含 URL/query/Header/token/ticket ID；审计失败不影响媒体。

**真实环境测试**

- 真实 OpenList 与 Bilibili 源各至少一条，覆盖 30 分钟播放、20 次随机 seek、音画差 ≤100 ms；中继路径与服务端 `server_media_bytes=0` 的对照必须可解释（中继不经过服务器媒体出口，但控制/遥测请求仍会计数）。
- 真实网络：同 LAN、手机热点、不同公网出口、VPN/源站代理出口；Wi-Fi/5G 切换、短断网、URL 过期、单流 403、跨源重定向。
- Windows 10 22H2 / Windows 11，单/双屏与 100%/150%/200% DPI；睡眠/恢复、断网/恢复、媒体键。
- Android 9/12/14 + 至少一台国产 OEM；Wi-Fi/5G/热点/VPN、15 分钟后台/锁屏/来电/拔耳机/PiP、蓝牙/Android Auto。
- 本机其他进程盗用演练：错误 token、扫描端口、PID 复用、同用户非播放器进程请求；全部拒绝且无媒体字节。
- 开放代理/SSRF 演练：请求任意 target、内网地址、metadata、localhost 其他端口；全部拒绝且审计不留敏感值。

**回滚演练**

- 播放中把 `local_relay_enabled` 置 false：listener 关闭、端口不可连、播放器在单次重试内进入服务端兜底或明确错误。
- 关闭 `server_proxy_v1_enabled` / `server_hls_v1_enabled`：回退图跳过禁用项，不伪造候选。
- 中继启动失败/绑定失败/认证失败：不直连绕过，按票据进入下一 transport。

## 8. 决策与后续

1. 现在维持 `Proposed`，不实施产品 `local-relay`；`local_relay_enabled` 继续默认 false，仅作发现 flag。
2. 先完成 S0/S4/S5 的真实片源、30 分钟、20 次 seek、音画差与真机矩阵；若现有 direct 路径全部通过，则关闭本 ADR 为 `Rejected`/不实施。
3. 若出现 §3.1 的硬性触发条件，按方案 A 在客户端实现适配器；实施前必须补齐 §7.2 的自动化与真机门禁，并由安全评审签字。
4. 任何新增服务端 transport、OpenAPI/Schema 变更或通用 CONNECT 语义，必须另立 ADR 和协议版本；不得用本 ADR 或 W0 探针绕过。
5. 与产品决策的关系：`docs/android-windows-client-plan.md` §13 的 7 项决策不因本 ADR 自动关闭；其中 Windows 最低系统、Android 最低版本、发布渠道、libmpv/FFmpeg 分发、WebDAV 直连、配额、诊断导出仍需产品签字。

## 9. 参考

- `docs/adr/0001-native-client-auth-and-ticket-boundaries.md` §4、§5、§6、§8、§9
- `docs/adr/0002-windows-player-engine.md` §4.1、§6
- `docs/adr/0003-android-player-engine.md` §6、§9
- `docs/android-windows-client-plan.md` §4、§8 S5/W3、§10.3、§11–§13
- `protocol/README.md`、`protocol/openapi.yaml`、`protocol/schemas/transport*.schema.json`、`protocol/schemas/stream-headers.schema.json`
- `spikes/windows-player/winui-libvlcsharp/tools/DoriyaMedia.WinUISpike.LoopbackRelayProbe/`
- `spikes/windows-player/tauri-mpv/src-tauri/src/player/relay.rs`
