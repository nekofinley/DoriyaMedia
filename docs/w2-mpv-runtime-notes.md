# W2 Windows native playback notes

- Status: W2 mainline integrated for local debug builds; release acceptance
  remains open
- Date: 2026-11-26
- Scope: Tauri product shell, playback tickets, mpv sidecar, Win32 child
  surface, Tauri commands, Vue native player, and WebView2 startup diagnosis
- Product status: playback is wired end to end, and WebView2 startup works in
  this workspace through `run-debug.ps1` (Low executable raised to Medium).
  mpv is still configured through launch-time environment variables, and
  packaged/Windows 10/11 startup is unverified

## 1. Current architecture

The Windows client is a Tauri 2 application with a Vue frontend. The WebView
never receives a media URL, headers, a ticket, or an mpv pipe path. The native
player exposes only the fixed `PlaybackView` projection.

```text
Vue NativePlayer.vue
  -> Tauri w2_player_* commands
  -> ClientManager / PlayerController
  -> ticket create, status, refresh and one-step transport fallback
  -> PreparedPlayback (validated, non-secret)
  -> MpvBackend
       -> MpvRuntime (sidecar + named-pipe IPC)
       -> TauriSurfaceHost (Win32 child HWND on the UI thread)
```

The relevant production files are:

```text
clients/windows/src-tauri/src/
  lib.rs
  commands.rs
  manager.rs
  api.rs
  player/controller.rs
  player/media.rs
  player/ipc.rs
  player/state.rs
  mpv/runtime.rs
  mpv/backend.rs
  mpv/surface_host.rs
  mpv/video_surface.rs
  mpv/windows_security.rs
webui/src/views/NativePlayer.vue
webui/src/platform/tauri.js
```

## 2. Playback and ticket behavior

- `PlayerController` owns ticket acquisition, probing, refresh, transport
  selection, and the backend generation.
- A start reserves its generation before any probe or HTTP request. A
  concurrent `stop()` fences that generation, so a late probe cannot start a
  backend after the user has left playback.
- A failed start only stops the backend if the current generation still
  matches the reservation. It cannot tear down a newer playback.
- Direct transports are consumed without status polling. Probing transports
  wait within a bounded 90-second probe window, then refresh once.
- Refresh must retain ticket identity, advance the transport, and avoid
  repeated fallback loops.
- W3 adds server-gated `direct-dash`; see `docs/w3-direct-dash.md` for its
  one-step server-HLS fallback, per-stream header switch, and rollback
  switches.
- Only the validated `PreparedPlayback` crosses into the backend. URLs,
  headers, capabilities, and ticket state stay on the Rust side.

## 3. mpv runtime

### 3.1 Process and IPC

The runtime imports the production `player::ipc` connection instead of
defining a second IPC contract. It launches mpv with:

- an absolute executable path;
- a mandatory SHA-256 digest checked through a handle held until process
  creation;
- an allowlisted child environment;
- a random single-instance named pipe restricted to the current user;
- only the client stdin and NUL output handles inheritable, with mpv reading
  IPC from `fd://0`;
- a Job Object with `KILL_ON_JOB_CLOSE` and `ACTIVE_PROCESS=1`, so mpv cannot
  spawn helper children and is killed when the parent closes the Job handle;
- current-user SID and token-session verification;
- an opt-in AppContainer profile (`DoriyaMedia.MpvPlayer.PublicInternet.v1`)
  with exactly `WinCapabilityInternetClientSid` and no
  `WinCapabilityPrivateNetworkClientServerSid`;
- startup, request, media-open, graceful-exit, and forced-exit deadlines.

The media URL, headers, ticket, token, and pipe path never appear in the mpv
command line.

### 3.2 Timeout fail-closed

Blocking IPC runs on a dedicated worker. If a request exceeds its deadline,
the runtime returns `IpcTimeout`, stops the child, and marks the connection
failed. Later requests return `Exited`. A timed-out worker is never joined
during shutdown; closing the child and pipe lets the blocked read leave.

Snapshot polling treats a transient metrics read failure as transient unless
the runtime reports `Exited` or `IpcTimeout`. A temporary property read must
not be mistaken for process death.

### 3.3 Media open and tracks

The ordered command plan is video headers, `loadfile`, then optional audio
headers and `audio-add`. The runtime waits for the primary `file-loaded` event
before switching the global `http-header-fields` property to the audio values
and sending `audio-add`; this mpv build rejects an auxiliary stream while the
primary file is still opening. The opened demuxers retain their per-stream
values across later Range requests. All of this remains within one 30-second
media-open deadline.

External audio remains fail-closed: after the media is loaded, the selected
external audio track and expected muxed audio role must be confirmed. If that
confirmation fails, playback is rejected and the child/surface are cleaned up.

External subtitles are an optional enhancement. `sub-add` runs only after the
primary media and audio roles have loaded. The backend exposes only non-secret
track metadata and never returns a subtitle capability URL to the WebView. It
prefers the first available `default` track, then a `forced` track, then ticket
order, and marks unsupported formats or tracks without a URL as unavailable.

Subtitle selection and disabling use a separate 1-based index (`0` disables).
The backend sends only `sub-add <safe-capability> select` or
`set_property sid no`. A failed load, unknown index, or unavailable track
returns a `subtitleErrorCode` in the current view without changing the verified
media/audio state. The Vue layer treats this as a local warning and does not
invoke the fatal playback cleanup path.

### 3.4 Network boundary

The sidecar retains the W0-verified defense-in-depth flags:

- `--no-config`
- `--no-load-scripts`
- `--no-autoload-files`
- `--load-unsafe-playlists=no`
- `--ytdl=no`
- `--tls-verify=yes`
- `--network-timeout=15`
- Lavf protocol whitelist and redirect cap

The whitelist follows the media policy: strict mode keeps
`https,tcp,tls,crypto,httpproxy`, while the debug-only loopback policy adds
`http`. Before this was wired the debug loopback fixture path could never
load: mpv rejected `http://127.0.0.1/...` even though the Rust URL validator
allowed it. The request is still gated by the explicit debug policy and a
loopback host, so a release build never gets `http`.

The default production policy is `job-restricted`: it enforces process
identity, the restricted handle list, and the single-process Job boundary,
but it is **not** a network sandbox. The W0 CONNECT relay is not part of the
product transport. Because Lavf requires `tcp` for normal HTTPS, nested
`tcp://` resources can still bypass the application-level protocol
whitelist and reach local/private endpoints. Do not describe the default
sidecar as egress fail-closed.

`SandboxPolicy::AppContainerInternetOnly` is implemented and exercised by an
opt-in real-mpv test. It creates or derives the named AppContainer profile and
passes `PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES`. The token is checked
after `CreateProcessW`: it must be an AppContainer, contain exactly the
InternetClient capability, and not contain PrivateNetworkClientServer. Named
pipe IPC grants the current user plus the AppContainer SID, keeps
`PIPE_REJECT_REMOTE_CLIENTS`, and verifies the resulting DACL. AppContainer is
only selected for strict (non-loopback) media and only when
`DORIYA_MPV_FORCE_APPCONTAINER=1` is set.

Measured on this machine (mpv `v0.41.0-244-gaf9c81fa1`, Windows 11 x64,
Medium-integrity test process):

| Mode | `fd://0` JSON IPC | `--wid` child | loopback TCP |
| --- | --- | --- | --- |
| `job-restricted` | pass | `class=mpv`, `WS_CHILD`, visible, 304x141 | reaches fixture |
| AppContainer InternetClient only | pass | no `WS_CHILD` appears in the unmodified host window; an earlier observation also saw only a hidden `mpv-smtc` top-level helper | kernel-denied; uncontained control run reaches the same listener |

The AppContainer `--wid` result is a measured compatibility limitation, not a
pass. The product window embeds mpv through `--wid`, so this prevents making
AppContainer the production playback default. The test does **not** claim an
exact UIPI or kernel mechanism: mpv did not surface a window-creation error,
and an attempted parent-HWND DACL grant in the test returned Win32 `6`
(`ERROR_INVALID_HANDLE`), so the desktop-window access prerequisite was not
proven either. Treat the result as "AppContainer plus this host window was not
usable on the measured build", not "Windows hard-blocks AppContainer `--wid`".
A future implementation should establish and verify the host-window security
boundary first, then rerun the opt-in test and update this matrix before the
policy changes.

Loopback media (`MediaPolicy::allow_loopback_http()`) deliberately suppresses
AppContainer, because InternetClient alone does not grant loopback access.
This keeps debug fixture tests working while making the exception explicit
and media-tier scoped; release builds never receive the loopback policy.

Operational switches:

- `DORIYA_MPV_FORCE_APPCONTAINER=1` requests AppContainer for strict media.
  This is an evaluation/compatibility switch, not the production default.
- `DORIYA_MPV_DISABLE_SANDBOX=1` removes AppContainer and the ActiveProcess
  limit and Job membership for rollback; diagnostics report `disabled-by-env`.
  It does not remove the restricted handle list, identity checks, or the
  bounded explicit shutdown cleanup.

The diagnostics export adds `mpv.isolation` (the mode used by the last
successful spawn in this process, or the configured policy before the first
spawn) and `mpv.sandbox_rollback` (whether the rollback variable is active).
Neither field contains the executable path, environment value, URL, or pipe
name.

## 4. Native video surface

`TauriSurfaceHost` owns all Win32 child-window work and marshals it to the
Tauri main thread. The parent/child relationship is revalidated before every
bounds update or destruction.

Late main-thread callbacks are guarded by a cancellation ticket:

- surface creation, bounds updates, and fullscreen changes can be cancelled
  when the caller times out;
- a cancellation and callback start race to one winner, so a late callback
  cannot create or move a surface for a newer playback generation;
- surface destruction deliberately remains eligible to run after a timeout.
  It revalidates the HWNDs and destroys only its own child, avoiding a
  permanent leak after bounded cleanup.

The Vue surface reports physical-pixel bounds after route/render changes,
invalidates its deduplication key after a successful open, and forces one
post-open send. A bounds RPC failure now becomes a visible, retryable failed
state; it is not silently ignored. Terminal status/control results stop the
backend before presenting the error overlay, because the native child window
is not inside Vue's stacking context.

## 5. Frontend behavior

`NativePlayer.vue`:

- watches `fileId` and stops the old session before opening a new file;
- records the file that actually opened and writes progress only for that
  session;
- fences open, poll, control, bounds, and fullscreen results with an
  `openGeneration`;
- retries a failed bounds send;
- keeps controls outside the Rust-owned video rectangle;
- never creates a `<video>`, iframe, canvas, or remote media URL.

## 6. Verification status

Current machine results:

- `cargo test --workspace --locked -- --test-threads=1`: 255 passed, 4
  opt-in real-mpv tests ignored in the normal run
- `cargo clippy --workspace --all-targets --locked -- -D warnings`: passed
- `pnpm test` in `webui`: 124 passed
- `pnpm build` in `webui`: passed
- `pnpm build:debug` in `clients/windows`: passed
- `pnpm test` in `clients/windows`: 4 boundary tests passed

The same debug build now starts a healthy `EBWebView` in the product profile
when launched through `clients\windows\run-debug.ps1`, which raises the
Low-labelled executable to Medium integrity first (see §7). Result:
1 `msedgewebview2.exe` child, 182 files in `EBWebView`, page load
started/finished, and zero WER 1000 events. Launching the same Low-labelled
binary directly still produces the empty window described in §7.1.

An opt-in test now drives the real installed mpv through the production
`MpvRuntime::spawn_with_policy` path, so the restricted `STARTUPINFOEX`
handle list, `fd://0` JSON IPC, Job Object membership, and SID/session
verification all stay in the loop. It serves a Header-checked synthetic MP4
plus a capability-shaped VTT over loopback HTTP and asserts the ordered
sequence `loadfile` → `file-loaded` → `sub-add … select` → `sid no` → four
position-checked seeks → `quit`, ending with no surviving child:

```powershell
Set-Location clients/windows/src-tauri
cargo test --locked real_mpv_end_to_end -- --ignored --nocapture
```

Result on this machine (mpv `v0.41.0-244-gaf9c81fa1`): the single-stream
smoke passes, with spawn plus the first `fd://0` acknowledgement taking
2.1-3.0 s against the 15 s startup budget. The test does not pass vacuously: changing
only the injected `Referer` makes the fixture answer `403` and the load fail,
and removing `http` from the debug whitelist fails the same way. The earlier
"`fd://0` setup timed out" observation is not reproducible through the
product runtime; it came from the ad-hoc smoke, not from this path.

The Job/WID and AppContainer opt-in tests use the same production runtime:

```powershell
Set-Location clients/windows/src-tauri
cargo test --locked real_mpv_job_restricted_wid_window -- --ignored --nocapture --test-threads=1
cargo test --locked real_mpv_appcontainer_ipc_wid_and_loopback_denial --no-run
$exe = Get-ChildItem target\debug\build\doriyamedia-windows -Recurse -Filter 'doriyamedia_windows_lib-*.exe' |
  Sort-Object LastWriteTime -Descending |
  Select-Object -First 1 -ExpandProperty FullName
icacls $exe /setintegritylevel M
& $exe real_mpv_appcontainer_ipc_wid_and_loopback_denial --ignored --nocapture --test-threads=1
```

Results: Job/WID attaches a visible `class=mpv` child
(`style=0x58000000`, `exstyle=0x4`) and exits with no surviving process. The
AppContainer test starts mpv, answers `mpv-version` over `fd://0`, verifies
the AppContainer token, observes no usable `--wid` child without claiming a
specific UIPI cause, proves the loopback listener is not reached, then proves
an uncontained control process does reach it before both children exit
cleanly. An attempted test-side parent-HWND DACL grant is not counted as
evidence because it failed with Win32 `6`. A Low-integrity test process cannot
create the AppContainer profile (`0x80070005`); that is a test-environment
limitation, not a product fallback path.

W3 adds an independent opt-in dual-stream smoke. It sends a synthetic
video-only MP4 through `loadfile` and a separate audio-only MP4 through
`audio-add`, verifies each stream receives its own injected headers, attaches
and disables a VTT subtitle, performs 20 position-checked seeks, and checks a
missing external audio source fails closed. It passed 3/3 consecutive runs.
See `docs/w3-direct-dash.md` for the full command and limitations.

These are source, unit, static-contract, and build results. They do not prove
real-media decoding, HDR, audio-device behavior, mixed-DPI placement,
packaged-installer startup, or Windows 10/11 startup.

## 7. WebView2 startup investigation

### 7.1 Root cause (closed for local debug builds)

The failure was not a WebView2, Chromium-flag, or product-code defect. It was
an integrity-level mismatch between the executable and the profile directory:

- this workspace is tagged Low integrity
  (`Mandatory Label\Low Mandatory Level:(OI)(CI)(NW)`), so every file under
  `clients\windows\src-tauri\target\debug\` inherits that label;
- Windows starts a process at the lower of its token IL and the executable
  file's IL, so the app started from `target\debug` ran at Low IL — even when
  launched by Medium-IL `explorer.exe`;
- the product profile lives under `%LOCALAPPDATA%`, which is Medium IL with
  no-write-up. A Low-IL process cannot create `EBWebView` there, WebView2
  fails to initialize the user data directory, and `msedgewebview2.exe`
  aborts in `msedge.dll +0x34b1d3e` with `0x80000003`.

That combination exactly explains the earlier evidence: the app window
stayed alive, no browser child appeared, the profile stayed at zero files, and
the crash signature repeated.

The failure reproduces as:

```text
msedgewebview2.exe 158.0.4370.33
msedge.dll +0x34b1d3e
exception 0x80000003
```

Confirmed by measurement:

| Executable location | Process IL | Profile directory | Result |
| --- | --- | --- | --- |
| `target\debug` (Low-labelled) | Low `S-1-16-4096` | product `%LOCALAPPDATA%` | alive, 0 children, no `EBWebView`, WER 1000 |
| `target\debug`, same exe | Low | any fresh `%LOCALAPPDATA%`, `%APPDATA%`, `%TEMP%`, `%USERPROFILE%`, `C:\Users\Public` dir | alive, 0 children, no `EBWebView` |
| `target\debug`, same exe | Low | `.tmp\w2-webview2\...` (Low-labelled) | 1 child, `EBWebView` created, page loads |
| same exe copied to `C:\Users\Public` | Medium `S-1-16-8192` | product `%LOCALAPPDATA%` | 1 child, `EBWebView` created, page loads |
| `target\debug`, exe raised to Medium with `icacls ... /setintegritylevel M` | Medium | product `%LOCALAPPDATA%` | 1 child, 154–184 files, page loads |
| same exe, product profile deleted and recreated empty | Medium | product `%LOCALAPPDATA%` | 1 child, fresh `EBWebView`, zero crash events |

Adding `(OI)(CI)L` to a `%LOCALAPPDATA%` directory also makes the Low process
succeed, which isolates integrity — not the path string, runtime version, or
`RemoveRedirectionBitmap` — as the variable. Magpie and Clash Nyanpasu both
run at Medium IL against the installed `158.0.4370.33` runtime, so the
runtime itself is healthy.

The earlier "`failed to create the WebView2 data directory: Access is denied.
(os error 5)`" rows were the same bug seen one step earlier: a Low-IL app
cannot create directories under the Medium-IL `%LOCALAPPDATA%` parent.

### 7.2 Developer workflow

`run-debug.ps1` now checks the executable's mandatory label with `icacls`
(`Get-Acl` does not expose it) and raises a Low-labelled binary to Medium
before launching:

```powershell
.\clients\windows\run-debug.ps1
```

Any rebuild rewrites the executable and re-inherits `target\debug`'s Low
label, so the check has to run per launch — that is why it lives in the
launcher. No `WEBVIEW2_*` environment variable, flag change, or profile move
is required.

`lib.rs` now logs process integrity at startup and emits an actionable
warning at Low IL, so this cannot again be mistaken for an empty Vue page:

```text
[WARN] process integrity is low (WebView2 cannot start; the workspace is tagged Low); expect an empty window until the executable is raised to Medium with `icacls <exe> /setintegritylevel M`
[INFO] process integrity is medium
```

`clients\windows\probe-webview2-profile.ps1` starts the debug build against the
real product profile (or `-DataDirectory`) and reports process/browser
children, WER 1000 count, `EBWebView`, and file count.

The product WebView2 data path is:

```text
%LOCALAPPDATA%\DoriyaMedia\windows-client\WebView2
```

### 7.3 Configuration

`tauri.conf.json` is the single source for `additionalBrowserArgs`. `lib.rs`
must not overwrite that value with a second argument list.

`create: false` is intentional. Both platform branches explicitly build the
main window from config. On Windows the builder additionally supplies the
explicit WebView2 data directory; the non-Windows branch still creates a
window so it cannot silently start with no UI.

The explicit data directory itself was never the bug. It is still a
diagnostic/configuration choice; nothing here proves that a signed installer
in a normal Medium-IL location starts healthily, because that artifact does
not exist yet. Before release:

1. build the debug artifact from a checkout that is not Low integrity, or
   copy the executable to a normal Medium-IL location, and launch it without
   any special environment variable;
2. verify `EBWebView` is created in a fresh LocalAppData profile on Windows
   10 and 11 with the current stable and minimum system WebView2 runtime;
3. confirm the packaged installer and auto-launch path do not inherit a Low
   or untrusted label (AppLocker/WDAC, EDR path policy, folder redirection);
4. only then decide whether the explicit directory stays in production.

This closes "product startup cannot create WebView2 in this workspace" for
debug builds. It does not close Windows 10/11 or packaged-installer
acceptance.

## 8. Open risks

- A real mpv sidecar now loads a Header-checked synthetic MP4 and a VTT
  through the production runtime, but only on loopback `http` with the debug
  policy, and only for about 3 seconds of content. No real Bilibili/OpenList
  media, HTTPS CDN source, HLS/DASH, HDR, 30-minute playback, audio-device
  switching, or sleep/resume acceptance has been completed.
- Mixed-DPI and multi-monitor placement are not verified.
- The sidecar is unsigned and only content-hash pinned in this build. An
  Authenticode signer policy and signed version manifest are still required.
- Process-level egress is not fail-closed by default: production uses
  `job-restricted`, not AppContainer. AppContainer with an Internet-only token
  is available behind `DORIYA_MPV_FORCE_APPCONTAINER=1` for strict media, but
  it has not been proven usable with the product's `--wid` embedding, and the
  failed HWND-DACL probe means the exact window/UIPI cause is still unknown.
- In this workspace the product WebView2 profile is healthy only when the
  executable is Medium integrity, which `run-debug.ps1` enforces. A rebuilt
  binary left directly in Low-labelled `target\debug` reproduces the empty
  window. Packaged, signed, Windows 10/11 and minimum-runtime startup are
  still unverified.
- Surface RPC timeout cannot undo an operation that has already started on
  the main thread; the ticket prevents late queued operations but does not
  cancel a Win32 call already in progress.
- Subtitle discovery/selection is covered by controlled backend and frontend
  tests, but not by real Bilibili/OpenList subtitle capabilities, real ASS/PGS
  rendering, or a long-running subtitle-switch matrix.

