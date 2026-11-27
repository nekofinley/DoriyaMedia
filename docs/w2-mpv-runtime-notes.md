# W2 Windows native playback notes

- Status: W2 mainline integrated for local debug builds; release acceptance
  remains open
- Date: 2026-11-26
- Scope: Tauri product shell, playback tickets, mpv sidecar, Win32 child
  surface, Tauri commands, Vue native player, and WebView2 startup diagnosis
- Product status: playback is wired end to end, but mpv is still configured
  through launch-time environment variables and the WebView2 startup failure
  is not closed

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
- `KILL_ON_JOB_CLOSE` Job Object membership;
- current-user SID and token-session verification;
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

The ordered command plan is headers, `loadfile`, then optional `audio-add`.
The runtime waits for `file-loaded` within one 30-second media-open deadline.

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

This is not process-level egress fail-closed. The W0 CONNECT relay is not
part of the product transport. Because Lavf requires `tcp` for normal HTTPS,
nested `tcp://` resources can still bypass an HTTP proxy/CONNECT boundary.
Production acceptance still needs WFP, AppContainer, a process firewall, or
equivalent network enforcement.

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

- `cargo test --workspace --locked -- --test-threads=1`: 204 passed
- `cargo clippy --workspace --all-targets --locked -- -D warnings`: passed
- `pnpm test` in `webui`: 124 passed
- `pnpm build` in `webui`: passed
- `pnpm build:debug` in `clients/windows`: passed
- `pnpm test` in `clients/windows`: 4 boundary tests passed

The latest debug build was launched outside the Codex shell as a normal user
process. It kept the app process alive but again created no WebView2 browser
child. The product profile still contained zero files, and Windows recorded two
`msedgewebview2.exe 158.0.4370.33` / `msedge.dll +0x34b1d3e` /
`0x80000003` Application Error events. This reproduces the existing failure; it
does not change the unresolved WebView2 status below.

An independent real-mpv IPC smoke using a locally generated 3-second MP4 and
VTT was attempted, but the `fd://0` setup timed out. A named-pipe run did
establish IPC and return `mpv-version`; the full media plus subtitle command
sequence has not yet completed. No real-mpv `loadfile`/`sub-add`/`sid no`
acceptance claim is made here.

These are source, unit, static-contract, and build results. They do not prove
real-media decoding, HDR, audio-device behavior, mixed-DPI placement, or a
successful WebView2 startup in the product profile.

## 7. WebView2 startup investigation

### 7.1 Reproduced failure

The installed runtime is WebView2 `158.0.4370.33`. Product startup without
special environment variables still produces:

```text
msedgewebview2.exe 158.0.4370.33
msedge.dll +0x34b1d3e
exception 0x80000003
```

The product WebView2 data path is:

```text
%LOCALAPPDATA%\DoriyaMedia\windows-client\WebView2
```

After a launch through `explorer.exe` (normal user token, no `WEBVIEW2_*`
environment variables), the app process stayed alive, but:

- two new events had the same WebView2 signature;
- no browser child remained;
- the product profile contained zero files and no `EBWebView`.

This is not closed.

### 7.2 Path matrix evidence

A minimal Tauri 2 probe using the same pinned Tauri/wry versions and no
environment-variable override was run with explicit data directories:

| Data directory | App | Browser child | WER 1000 | EBWebView |
| --- | --- | --- | --- | --- |
| workspace profile | alive | 1 | 0 | present, 165 files |
| fresh `%LOCALAPPDATA%\tmp-wv2-matrix-short` | setup failed | 0 | 0 | absent |
| fresh `%LOCALAPPDATA%\DoriyaMedia\windows-client\WebView2-matrix` | setup failed | 0 | 0 | absent |
| exact product profile | alive | 0 | 2 | absent |

The fresh LocalAppData paths failed before WebView2 creation with:

```text
failed to create the WebView2 data directory: Access is denied. (os error 5)
```

The workspace path is writable by the current execution context; the fresh
LocalAppData paths are not. This is a directory-write/token/policy problem,
not evidence that another Chromium feature flag will fix the product crash.
The exact existing product directory is writable enough to reach Chromium but
still crashes before creating `EBWebView`.

Prior experiments already established:

- copying the runtime or moving the profile to the workspace can succeed;
- WebView2 runtime 155 also produced the same crash shape;
- Magpie can use the installed 158 runtime;
- several Chromium flag sets, including removing
  `RemoveRedirectionBitmap`, did not isolate the failure.

Do not keep adding flags as the primary fix.

### 7.3 Configuration

`tauri.conf.json` is the single source for `additionalBrowserArgs`. `lib.rs`
must not overwrite that value with a second argument list.

`create: false` is intentional. Both platform branches explicitly build the
main window from config. On Windows the builder additionally supplies the
explicit WebView2 data directory; the non-Windows branch still creates a
window so it cannot silently start with no UI.

The explicit data directory is a diagnostic/configuration choice, not a
verified fix. Before release:

1. reproduce with a normal interactive user token outside the Codex sandbox;
2. verify the same exe and runtime can create `EBWebView` in a fresh
   LocalAppData profile;
3. compare the exact product directory with a renamed/recreated directory;
4. inspect EDR/path policy, SACL, token integrity, and redirected profile
   policy if every LocalAppData path still fails;
5. only then decide whether the explicit directory stays in production.

If the user environment can start the app and WebView2 but this execution
context cannot, record that scope explicitly. Do not turn a sandbox-only
success into a product release claim.

## 8. Open risks

- No real mpv playback, real Bilibili/OpenList media, 30-minute playback,
  HDR, 20 randomized seeks on real media, audio-device switching, or
  sleep/resume acceptance has been completed.
- Mixed-DPI and multi-monitor placement are not verified.
- The sidecar is unsigned and only content-hash pinned in this build. An
  Authenticode signer policy and signed version manifest are still required.
- Process-level egress is not fail-closed.
- The product WebView2 profile has not produced a healthy `EBWebView`.
- Surface RPC timeout cannot undo an operation that has already started on
  the main thread; the ticket prevents late queued operations but does not
  cancel a Win32 call already in progress.
- Subtitle discovery/selection is covered by controlled backend and frontend
  tests, but not by real Bilibili/OpenList subtitle capabilities, real ASS/PGS
  rendering, or a long-running subtitle-switch matrix.

