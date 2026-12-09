# W3 Windows direct-dash notes

- Status: product direct-dash wired for local debug builds; real-source and
  long-duration acceptance remain open
- Date: 2026-11-28
- Baseline: `2372570` plus the W3 working changes
- Scope: Windows `direct-dash` media loading, per-stream ticket headers,
  one-step server-transport fallback, capability reporting, and opt-in real-mpv
  smoke coverage

## 1. Product path

The existing W2 flow is unchanged in its trust boundary: the WebView receives
only the fixed `PlaybackView`. Ticket state, media URLs, stream headers, and
feature flags stay on the Rust side.

For a direct ticket, the controller now:

1. reads the server-owned `direct_http_enabled`, `server_proxy_v1_enabled`,
   `direct_dash_enabled`, and `server_hls_v1_enabled` gates from
   `/api/v1/meta`;
2. advertises `supports_dash_merge = direct_dash_enabled`;
3. builds `preferred_transports` from exactly the enabled gates and rejects
   any issued transport whose gate is off;
4. accepts a direct-dash issuance only when it has exactly one `video` and
   one `audio` stream, with no muxed stream;
5. validates both stream URLs and the allowlisted headers before the backend
   is opened;
6. installs the video headers, loads the video, waits for `file-loaded`, then
   installs the audio headers and forwards the audio URL to `audio-add`.

Subtitles remain on the existing optional path. `sub-add ... select` runs only
after the primary file and expected audio role have loaded. `sid no` disables
subtitles without failing playback, and no subtitle capability URL reaches
the WebView.

## 2. Header boundary

mpv v0.41 exposes one global `http-header-fields` property. A probe against
the installed binary confirmed the property is captured by each demuxer when
its URL is opened, so the safe sequence is:

1. set the video headers;
2. `loadfile` the video;
3. wait for the primary `file-loaded` event;
4. set the audio headers;
5. `audio-add ... select` the audio.

A separate 30-second dual-stream probe performed 20 seeks after this switch.
It observed 24 video Range requests and 18 audio Range requests; every video
request retained the video Referer/User-Agent and every audio request retained
the audio values. Before attaching a subtitle, the backend clears
`http-header-fields` to an empty array. The following 20 seeks still kept the
per-stream headers, while the capability-shaped subtitle request carried no
Referer. The controller therefore validates and forwards the two stream
header maps independently rather than requiring equality.

The forwarded surface is limited to:

- `Accept`
- `Accept-Language`
- `Origin`
- `Referer`
- `User-Agent`

Cookie, Authorization, account tokens, arbitrary headers, URL user-info,
fragments, and plain HTTP outside the explicit loopback debug policy are
rejected. No Cookie, token, full URL, query string, raw header set, or pipe
path is written to logs. The opt-in fixture rejects a video request carrying
the audio value and an audio request carrying the video value.

## 3. Fallback semantics

Direct transports share one bounded recovery path, but use different
transport-specific fallback rules:

- a failed direct open first tries the same ticket's refresh endpoint once;
- the refreshed issuance must keep the ticket identity, be `consuming`,
  include a transport, and advance to the first enabled next server transport
  in `remaining_transports`;
- `direct-http` accepts `server-proxy` or `server-hls` as that next transport,
  while `direct-dash` accepts only `server-hls` and never `server-proxy`;
- disabled transports are skipped when selecting the expected next candidate,
  and a refreshed issuance that does not equal that candidate is rejected;
- the refreshed server transport is validated and opened once;
- a failed replacement is terminal, and no second refresh is attempted;
- refresh is unavailable when no enabled next server transport is advertised;
  the original direct failure is then returned.

Mid-playback media failure uses the same ticket-preserving refresh, gated by
`media_failed` from the backend snapshot. The controller records that a
recovery was attempted, so a later status poll cannot start a refresh loop.
The handle records the transport that actually opened, not the transport that
was originally issued.

The backend drains mpv events while reading metrics and applying controls.
This is required for an asynchronous `end-file(error)`, such as an interrupted
audio Range request, to reach `PlayerState::Error` and surface as
`media_failed`. The last finite `time-pos` is retained for the failed
projection so the server-transport replacement can seek back near the failure
point.

The existing capability probe remains responsible for server-proxy/server-HLS
capability failures, but it is not entered when the required next transport is
disabled. Direct transports are never probed as entitlement URLs; their direct
failure goes through the explicit one-step fallback above.

## 4. Rollback switches

- `direct_dash_enabled=false`: the client stops advertising
  `supports_dash_merge`, stops requesting `direct-dash`, and rejects a direct
  issuance if a server violates the gate. `direct-http` and the existing
  fallback path remain available.
- `direct_http_enabled=false`: `direct-http` is neither requested nor accepted.
- `server_proxy_v1_enabled=false`: `server-proxy` is neither requested nor
  accepted, and a direct-http failure skips it in favor of an enabled
  `server-hls` candidate.
- `server_hls_v1_enabled=false`: no server-HLS is requested or advertised as
  a fallback; a direct failure is reported instead of refreshing into a
  transport the server has disabled.
- `local_relay_enabled=false` remains the default. Product `local-relay` is
  deliberately not implemented in this task; the W0 CONNECT/PID egress guard
  is not a product transport and is not wired into this path.

Changing the server flags does not require a client rebuild because the
client derives both capability and preference order from the current meta
response at each start.

## 5. Verification

Commands run from `clients/windows/src-tauri` unless noted:

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo test --locked real_mpv_end_to_end_loads_subtitle_and_seeks -- --ignored --nocapture
cargo test --locked real_mpv_end_to_end_dual_stream -- --ignored --nocapture
```

Frontend checks:

```powershell
Set-Location clients/windows
pnpm test
Set-Location ../../webui
pnpm test
```

Current machine results: `cargo fmt --all -- --check` and
`cargo clippy --workspace --all-targets --locked -- -D warnings` pass; the
Rust workspace tests pass with **255 passed, 4 opt-in real-mpv tests
ignored** in the normal run; `pnpm test` passes 4/4 in `clients/windows` and
124/124 in `webui`; `pnpm tauri build --debug` produces
`target/debug/doriyamedia-windows.exe`; a controlled launch through
`clients/windows/run-debug.ps1` produced a responding main window, one
`msedgewebview2.exe` child, and WebView2 page-load started/finished entries.
The W2 single-stream real-mpv smoke passes; the dual-stream real-mpv smoke
passes **3/3** consecutive runs with mpv `v0.41.0-244-gaf9c81fa1`, a hidden
Win32 `--wid`, the production `fd://0` spawn path, loopback synthetic
video/audio MP4s, a VTT capability, video/audio/subtitle GET checks, distinct
video and audio Referer/User-Agent values, `loadfile` → `file-loaded` →
audio header switch → `audio-add select` → subtitle header clear → `sub-add
select` → `sid no` → 20 position-checked seeks → stop, and a missing-audio
fail-closed probe. The dual-stream fixture also rejects cross-stream header
reuse. Spawn plus the first `fd://0` acknowledgement was 2.13–2.21 s against
the 15 s budget.

The separate Job/WID and AppContainer opt-in tests also pass. AppContainer
with only InternetClient keeps `fd://0` IPC working and loopback TCP is
kernel-denied, but no usable `--wid` child appears; the exact UIPI cause was
not proven, so this is a compatibility limitation rather than a claimed hard
OS block. See `docs/w2-mpv-runtime-notes.md` §3.4 for the matrix. Production
remains `job-restricted`, with AppContainer available only for strict media
behind `DORIYA_MPV_FORCE_APPCONTAINER=1` and rollback via
`DORIYA_MPV_DISABLE_SANDBOX=1`.

A separate non-committed 30-second probe exercised the same header sequence
under `--cache=no`: 20 seeks produced 24 video Range requests and 18 audio
Range requests, all with the stream-local values after reuse; the subtitle
request had no Referer. This probe used generated files only under
`.tmp/w3/`, not repository fixtures.

The four opt-in tests are ignored by default because they require an installed
mpv and a desktop session for `--wid`. Set `DORIYA_MPV_PATH` to use a
different absolute executable path; otherwise the test uses
`C:\Program Files\MPV Player\mpv.exe`.

## 6. Not covered / residual risks

- No real Bilibili or OpenList direct-dash run: no real CDN expiry, region
  rejection, audio-only interruption, or 30-minute session has been tested.
- No real audio/video drift measurement. The synthetic smoke proves track
  selection and seek behavior, not a 100 ms A/V bound on long media.
- The per-stream header sequence is verified only against this installed
  mpv v0.41 build. A future mpv upgrade must retain the probe evidence before
  the capability remains enabled.
- The mid-playback recovery path is covered by controller and backend unit
  tests plus the 30-second header probe, but not by a real Bilibili CDN
  interruption.
- Product `local-relay` is unimplemented; enabling the discovery flag has no
  runtime effect and must not be treated as a relay implementation.
- The W0 egress guard is not a process-level network boundary. Lavf must keep
  `tcp` for ordinary HTTPS, so a future full network-isolation claim still
  needs WFP, an effective AppContainer/`--wid` path, a process firewall, or
  equivalent enforcement.
- The product default is `job-restricted`, not network isolation. AppContainer
  with only InternetClient was measured (see `docs/w2-mpv-runtime-notes.md`
  §3.4): `fd://0` IPC and loopback denial work, but `--wid` did not produce a
  usable child window and the exact UIPI cause was not proven. Direct-dash
  therefore does not claim AppContainer network isolation in production.
- Strict media gates AppContainer behind `DORIYA_MPV_FORCE_APPCONTAINER=1`;
  loopback debug media deliberately uses the Job policy so fixtures remain
  reachable. `DORIYA_MPV_DISABLE_SANDBOX=1` is the rollback switch and is
  reported as `disabled-by-env` in diagnostics.
- The test binary uses a synthetic loopback fixture and a debug-only HTTP
  policy. Release builds do not allow that loopback exception.

## 7. mpv runtime findings from the smoke

The earlier W2 ad-hoc `fd://0` timeout is not reproducible through
`MpvRuntime::spawn_with_policy`; the production path has repeatedly answered
`mpv-version` within the startup budget.

During the dual-stream work, the concrete failure was ordering rather than
IPC transport: `audio-add` is rejected when it is sent before the primary
file's `file-loaded` event. The runtime now explicitly waits for that event
before switching to the audio headers and attaching external audio. A second
finding was that mpv keeps events on the IPC replies used for metrics; the
backend now applies those events instead of discarding them. The opt-in smoke
also keeps the missing audio probe at the end of the session so its terminal
events cannot poison a subsequent valid open. `audio-add` rejection maps to
the retryable `MediaAudioLoadFailed` path, and a missing selected external
track confirms the same failure class instead of being mislabeled as a decode
failure.
