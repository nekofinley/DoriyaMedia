# W4 Windows 系统集成（媒体控制、恢复、DPI）

本文记录 W4 中“系统集成”这一半的实现边界。签名、更新清单、降级保护、CI
与诊断导出由发布集成负责人另行维护。

## 实现

### 媒体键、任务栏与 SMTC

- `player/system_integration.rs` 通过
  `ISystemMediaTransportControlsInterop::GetForWindow` 将当前 Tauri 主窗口
  绑定到 `SystemMediaTransportControls`。
- 播放状态、暂停状态与时间轴由 `w2_player_open/control/status/stop` 返回的
  脱敏 `PlaybackView` 同步到 SMTC；不读取 WebView DOM，也不把源 URL 或 Header
  交给 shell。
- `Play/Pause/Stop/Seek` 通过现有 `ClientManager` 播放命令执行，因此仍受
  票据、transport gate、generation fence 和 mpv IPC allowlist 约束。
- 展示信息只包含固定应用标题和固定应用 ID。文件 ID、票据、Cookie、
  Authorization、完整源 URL、原始 Header 和本地路径均不进入 SMTC。

### 睡眠/恢复与断网恢复

- 使用 `PowerRegisterSuspendResumeNotification(DEVICE_NOTIFY_CALLBACK)` 接收
  睡眠/恢复事件；使用 `NotifyIpInterfaceChange` 接收网络接口变化。
- 事件经过 3 秒防抖和 single-flight 合并，避免一次网络切换触发多路 ticket
  请求或 refresh 循环。
- 恢复时先检查当前票据状态。健康播放只做状态确认，不主动切换 transport；
  若 native backend 报告媒体失败，则使用票据给出的下一步 transport 从当前
  位置做一次 fallback，语义与现有 `controller.rs` 相同。
- 健康播放遇到临时性票据检查失败（`network_unavailable`、`network_timeout`、
  `server_error`、`internal_error`、`rate_limited`）时保持原播放，不把一次
  5xx 或离线检测升级为停止；只有票据过期/吊销/耗尽、重新认证或协议错误等
  终态才停止并给出可重试提示。媒体已失败时任何无法完成的恢复都会停止后端。
- 从 `ServerProxy` 出发且票据仍给出 `server-hls` 时允许一步回退；从
  `ServerHls` 出发没有下一跳。`DirectDash` 仍只允许 `server-hls`。
- 恢复失败会停止 native backend，并向 WebView 返回固定
  `playback_recovery_failed`；播放页显示“系统或网络恢复后未能续播，请点击
  重试”，不展示服务端响应正文、源地址或 Header。

### DPI、多屏与全屏几何

- native 子窗口的 bounds 始终是父窗口客户区内的物理像素矩形；后端继续用
  `GetClientRect` 裁剪并拒绝越界或空矩形。
- `NativePlayer.vue` 监听 `resize`、`ResizeObserver`、`visualViewport`、
  `scroll` 与 `(resolution: Ndppx)` 媒体查询。DPI 比变化后重新注册查询并强制
  重发 bounds，避免全屏或跨屏后沿用旧比例。
- 全屏切换完成后等待一次 Vue `nextTick`，再强制同步当前 surface；全屏仍由
  Tauri 在窗口所在 monitor 上执行，native 子窗口只覆盖 WebView 报告的画面矩形。
- 代码不假设主屏原点，也不把窗口屏幕坐标写入 WebView；跨屏只改变 WebView
  客户区尺寸和设备像素比。

### 字幕菜单

- `NativePlayer.vue` 已接现有脱敏字幕视图，提供轨道选择、关闭字幕、强制字幕
  标记和“不可用”禁用态。
- 字幕切换失败只设置本地 `subtitleErrorCode`，不会停止音视频；轨道不可用、
  格式不支持、加载失败各有固定提示。
- 前端测试覆盖菜单存在、关闭选项、不可用轨道禁用和切换命令。

## 回滚开关

- `DORIYA_DISABLE_SMTC=1`：跳过 SMTC/任务栏初始化，播放与 IPC 不受影响。
- `DORIYA_DISABLE_SYSTEM_RECOVERY=1`：跳过电源与网络监听；用户手动重试和原有
  票据失败处理仍可用。
- 服务端原有 `native_player_enabled`、`direct_http_enabled`、
  `direct_dash_enabled`、`server_proxy_v1_enabled` 和
  `server_hls_v1_enabled` 仍是最终急停开关。

## 验证矩阵

| 项目 | 结果 | 说明 |
| --- | --- | --- |
| Rust 单元测试：resume 健康路径 | 通过 | 健康播放只查票据，不 refresh、不重开 |
| Rust 单元测试：resume 时媒体已失败 | 通过 | `failed` 不再被入口跳过，按票据从当前位置回退 |
| Rust 单元测试：临时性票据检查错误 | 通过 | 5xx/网络类错误不停止健康播放 |
| Rust 单元测试：server-proxy → server-hls | 通过 | 媒体失败后从当前位置做一次回退 |
| Rust 单元测试：one-shot recovery | 通过 | 第二次恢复不再发 refresh |
| 前端：DPI/visualViewport/全屏重同步 | 通过 | 源码契约测试 |
| 前端：字幕菜单与不可用轨道 | 通过 | 源码契约测试 |
| 单屏 100% DPI 启动冒烟 | 通过 | debug exe 启动，`tauri.localhost` 页面加载完成，无 SMTC/电源/网络注册告警 |
| NSIS 打包 | 未通过（发布半张） | exe 构建成功；打包器下载 NSIS 3 时网络中断，需由发布集成重跑 |
| 单屏 150%/200% DPI | 未实测 | 当前自动化环境无法切换真实显示缩放 |
| 双屏/混合 DPI 跨屏 | 未实测 | 当前环境无双物理显示器 |
| 真实睡眠/恢复 | 未实测 | 需要真实桌面会话与电源事件 |
| 真实断网/恢复 | 未实测 | 需要可控网卡或路由切换 |
| 媒体键/任务栏按钮真实交互 | 未实测 | 需要登录并开始真实播放；初始化失败只降级，不影响播放 |

## 风险

- SMTC 的 WinRT 回调线程与 Tauri 主线程不同；当前只把命令投递到 async
  runtime，不直接跨线程操作 HWND 或 mpv。
- 电源/网络注册句柄与回调 context 按进程生命周期保留，避免 Tauri state
  析构时与 in-flight 回调竞态；这是有限、固定的内存占用。
- 网络事件可能早于 DHCP/DNS 就绪。当前防抖后允许一次恢复；若媒体仍未失败，
  保持播放，后续播放失败仍会走原有一次性恢复。
- 睡眠恢复和前端 1 秒 status 轮询可能同时触发媒体恢复，但 controller 的
  operation mutex 与 `media_recovery_attempted` 保证最多一次回退。
- 多屏与混合 DPI 的真实 surface 几何尚未在物理双屏上验证，发布前仍需目标
  机器矩阵。
