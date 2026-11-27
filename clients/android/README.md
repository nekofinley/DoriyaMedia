# DoriyaMedia Android client (A1)

Compose + MVVM Android shell: device authorization, library browsing, item
detail, season/episode navigation, progress, and server/account settings.
Native playback belongs to A2 and is deliberately absent here.

## Modules

```text
clients/android/
  app/              Application wiring, navigation, Custom Tab launcher,
                    version gate, debug-only cleartext policy
  core/network/     API v1 models, ApiClient, PKCE, stable error mapping
  core/security/    Keystore-wrapped data key, AES-GCM session codec,
                    encrypted file storage, SessionManager refresh state machine
  feature/library/  LibraryApi, view models, Compose screens and theme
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

## Commands

```powershell
Set-Location C:\Users\Administrator\DoriyaMedia\clients\android
.\gradlew.bat :app:lintDebug :app:testDebugUnitTest :app:assembleDebug
.\gradlew.bat :core:network:testDebugUnitTest :core:security:testDebugUnitTest
.\gradlew.bat :feature:library:testDebugUnitTest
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

- JVM: 48 tests pass (API fixtures, PKCE, URL policy, session codec,
  refresh/reuse/revocation behavior, view models, version gate).
- Emulator (API 37 x86_64 ATD): 4 instrumented tests pass, including real
  Android Keystore encrypt/decrypt, missing-key fail-closed, and Custom Tab URL
  policy.
- Manual flow against a local server: setup → connect → authorize in a browser
  → Home → Settings (device list) → revoke → back to authorization. Session
  survives a process restart.
- `:app:lintDebug` reports 0 errors (dependency-version and launcher-icon
  advisories only).

## Not verified

- Android 9/12/14 physical devices, Wi-Fi/5G switching, real server TLS and
  real media libraries.
- Progress write is implemented and unit-tested at the API layer, but no
  playback exists yet, so no end-to-end progress sync happens in A1.
- The API 37 ATD screenshots render black (known ATD compositor limitation);
  screens were verified through the accessibility tree instead.
