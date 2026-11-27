# DoriyaMedia Android client (A1 + A2 + A3)

Compose + MVVM Android shell: device authorization, library browsing, item
detail, season/episode navigation, Media3 playback, progress reporting, and
server/account settings. Native playback supports `direct-http`,
`server-proxy`, `server-hls`, and merged `direct-dash` (one video plus one
audio stream). `direct-dash` falls back only to `server-hls`; when the server
does not enable HLS, the player reports an explicit `fallback_unavailable`
error instead of retrying the same transport or falling back to
`server-proxy`.

Playback runs in an ExoPlayer owned by the player view model, with a
`MediaSessionService` foreground host, media notification controls, audio
focus, pause on headphone disconnect, and basic Picture-in-Picture. The
`libmpv_fallback_enabled` switch is plumbed through the player state machine
but always selects Media3 today; no native libmpv/FFmpeg runtime is bundled.

## Modules

```text
clients/android/
  app/              Application wiring, navigation, Custom Tab launcher,
                    version gate, debug-only cleartext policy
  core/network/     API v1 models, ApiClient, PKCE, stable error mapping
  core/security/    Keystore-wrapped data key, AES-GCM session codec,
                    encrypted file storage, SessionManager refresh state machine
  core/player/      ticket flow, transport/header policy, OkHttp + Media3 data
                    source, HLS, merged direct-dash, subtitles, recovery, and
                    progress writes
  feature/library/  LibraryApi, view models, Compose screens and theme
  feature/player/   Compose player, controls, MediaSession host seam,
                    server-gated feature flags, fail-closed libmpv switch
```

`core:network` has no Android dependency beyond `okhttp`, so its contract tests
run as plain JVM tests against `protocol/fixtures/*.json` and MockWebServer.

## Security boundaries

- The refresh token is never written in plaintext. A random AES-256 data key is
  wrapped by a non-exportable Android Keystore key (`session.key`), and the
  session JSON is AES-256-GCM encrypted (`session.bin`). Both files live in the
  app's private `filesDir` and are excluded from cloud backup and device
  transfer.
- Corrupt or undecryptable storage fails closed: the files are removed and the
  user is asked to authorize again. It is never downgraded to plaintext.
- The access token is held in memory only. A 401 triggers exactly one refresh
  and retry; `refresh_token_invalid`, `refresh_reuse_detected` and
  `device_revoked` revoke the local session and ask for reauthorization.
- The PKCE verifier and device code live in the authorization view model for
  one flow. The UI receives only the short user code and the validated browser
  URL. Authorization URLs with credentials, fragments or a mismatched `code`
  are rejected.
- Production builds accept HTTPS only. Debug builds additionally accept HTTP
  for `10.0.2.2`, `localhost` and `127.0.0.1` through a debug-only network
  security config; the release manifest keeps `usesCleartextTraffic=false`.
- No source URL, ticket, header, cookie or token is logged. API errors are
  branched on the stable `error.code`, not on display messages.
- Playback source URLs and headers stay in `core:player`; the Compose layer
  receives only fixed player state and opaque track selections. Remote
  transports are limited to HTTPS unless the explicit debug loopback policy
  applies, redirects are constrained, and each direct-dash stream gets its own
  sanitized headers, URL policy and DataSource origin.

## Commands

```powershell
Set-Location C:\Users\Administrator\DoriyaMedia\clients\android
.\gradlew.bat :app:lintDebug :app:testDebugUnitTest :app:assembleDebug
.\gradlew.bat :core:network:testDebugUnitTest :core:security:testDebugUnitTest
.\gradlew.bat :core:player:testDebugUnitTest :feature:library:testDebugUnitTest
.\gradlew.bat :feature:player:testDebugUnitTest
.\gradlew.bat :app:connectedDebugAndroidTest
.\gradlew.bat :core:player:connectedDebugAndroidTest
.\gradlew.bat :app:bundleRelease
```

`local.properties` pins the SDK path locally and is gitignored. Dependency
resolution needs network access to Google Maven and Maven Central.

## Device authorization

1. `POST /api/v1/auth/device/authorizations` with an S256 challenge.
2. Show `user_code`; open `verification_uri_complete` in a Chrome Custom Tab.
3. Poll `POST /api/v1/auth/device/token` no faster than `retry_after_seconds`.
4. On success the encrypted session is stored and navigation switches to Home.

The approval page is the existing Web UI (`/device`); the app never collects
credentials and never renders a WebView.

## Verified on this machine

- JVM: all module unit tests pass, covering API fixtures, PKCE and URL policy,
  encrypted session behavior, playback ticket/recovery/header policy, progress
  queues, direct-dash validation/fallback ordering, player feature gates, and
  view models.
- `:app:lintDebug` passes for the integrated app with 0 errors (13 warnings,
  including the expected exported `MediaSessionService` warning and newer
  dependency suggestions).
- `:app:assembleDebug` and `:app:bundleRelease` pass. The AAB is unsigned
  because A3 does not add a release signing key.
- Earlier A1 emulator run (API 37 x86_64 ATD): 4 instrumented tests passed,
  including real Android Keystore encrypt/decrypt and Custom Tab URL policy.
- API 37 x86_64 ATD, `:app:connectedDebugAndroidTest`: 8/8 passed, covering
  Keystore, Custom Tab URL policy, the media-playback foreground service
  declaration, PiP declaration, a real `MediaSession` controller receiving core
  transport commands, and a foreground media notification posted by
  `MediaSessionService` for active playback.
- API 37 x86_64 ATD, `:core:player:connectedDebugAndroidTest`: 10/10 passed.
  The direct-dash cases use real HTTPS loopback video and audio sources and
  Media3 `MergingMediaSource`, assert both track types, run 20 position-checked
  seeks, verify per-stream `Referer` isolation, and verify a missing audio
  stream produces a 404 followed by real server-HLS fallback playback.
- Manual flow against a local server: setup → connect → authorize in a browser
  → Home → Settings (device list) → revoke → back to authorization. Session
  survives a process restart.

## Not verified

- Android 9/12/14 physical devices, Wi-Fi/5G switching, real server TLS and
  real media libraries.
- Real Bilibili DASH streams, 30-minute sessions, CDN URL expiry and the
  100 ms audio/video drift criterion were not measured. The direct-dash
  emulator test proves merge, tracks, seeking and fallback, not long-run sync.
- Background playback was not held for 15 minutes; notification action
  buttons, lock-screen controls, incoming calls and real headphone-disconnect
  behavior were not exercised on a physical device.
- PiP was checked only through manifest capability and build/lint. The ATD
  image may not support PiP, so an actual PiP window was not asserted.
- No libmpv/FFmpeg compatibility engine is integrated. Enabling
  `libmpv_fallback_enabled` is fail-closed to Media3 and surfaces the
  `libmpv_unavailable` / `libmpv_not_integrated` reason.
- The API 37 ATD screenshots render black (known ATD compositor limitation);
  screens were verified through the accessibility tree instead.
