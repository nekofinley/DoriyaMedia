# DoriyaMedia Android client (A1 + A2)

Compose + MVVM Android shell: device authorization, library browsing, item
detail, season/episode navigation, Media3 playback, progress reporting, and
server/account settings. Native playback supports `direct-http`,
`server-proxy`, and `server-hls`; Android does not yet merge `direct-dash`.

## Modules

```text
clients/android/
  app/              Application wiring, navigation, Custom Tab launcher,
                    version gate, debug-only cleartext policy
  core/network/     API v1 models, ApiClient, PKCE, stable error mapping
  core/security/    Keystore-wrapped data key, AES-GCM session codec,
                    encrypted file storage, SessionManager refresh state machine
  core/player/      ticket flow, transport/header policy, OkHttp + Media3 data
                    source, HLS, subtitles, recovery, and progress writes
  feature/library/  LibraryApi, view models, Compose screens and theme
  feature/player/   Compose player, controls, server-gated feature flags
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
  applies, redirects are constrained, and `direct-dash` is rejected until a
  dual-source player is implemented.

## Commands

```powershell
Set-Location C:\Users\Administrator\DoriyaMedia\clients\android
.\gradlew.bat :app:lintDebug :app:testDebugUnitTest :app:assembleDebug
.\gradlew.bat :core:network:testDebugUnitTest :core:security:testDebugUnitTest
.\gradlew.bat :core:player:testDebugUnitTest :feature:library:testDebugUnitTest
.\gradlew.bat :feature:player:testDebugUnitTest
.\gradlew.bat :app:connectedDebugAndroidTest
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
  queues, player feature gates, and view models.
- `:app:lintDebug` passes for the integrated A1 + A2 app.
- Earlier A1 emulator run (API 37 x86_64 ATD): 4 instrumented tests passed,
  including real Android Keystore encrypt/decrypt and Custom Tab URL policy.
- Manual flow against a local server: setup → connect → authorize in a browser
  → Home → Settings (device list) → revoke → back to authorization. Session
  survives a process restart.

## Not verified

- Android 9/12/14 physical devices, Wi-Fi/5G switching, real server TLS and
  real media libraries.
- The A2 Media3 HTTPS/HLS/header/redirect/subtitle instrumented tests were not
  rerun after the latest changes because no Android device was attached; JVM
  tests and lint do not replace device acceptance.
- Progress writes and playback recovery are implemented and unit-tested, but
  long-session progress sync, real CDN expiry, and audio/video drift are not
  verified.
- The API 37 ATD screenshots render black (known ATD compositor limitation);
  screens were verified through the accessibility tree instead.
