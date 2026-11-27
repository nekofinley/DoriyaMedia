import {
  ApiError,
  isTerminalSessionError,
  normalizeDiagnosticsExport,
  normalizePlaybackView,
  normalizeUpdateStatus,
  PLATFORM_KIND,
  PlatformUnavailableError,
} from './contract.js'

export const TAURI_COMMANDS = Object.freeze({
  BOOTSTRAP: 'w1_bootstrap',
  SET_SERVER: 'w1_set_server',
  SESSION: 'w1_session',
  RETRY_SESSION: 'w1_retry_session',
  DEVICE_START: 'w1_start_device_auth',
  DEVICE_POLL: 'w1_poll_device_auth',
  DEVICE_OPEN_BROWSER: 'w1_open_auth_browser',
  DEVICE_CANCEL: 'w1_cancel_device_auth',
  DEVICES: 'w1_devices',
  DEVICE_REVOKE: 'w1_revoke_device',
  AUTH_LOGOUT: 'w1_logout',
  LIBRARIES_LOAD: 'w1_libraries',
  HOME_LOAD: 'w1_home',
  ITEMS_LOAD: 'w1_items',
  ITEM_LOAD: 'w1_item',
  PROGRESS_GET: 'w1_progress',
  PROGRESS_SAVE: 'w1_save_progress',
  PLAYER_OPEN: 'w2_player_open',
  PLAYER_CONTROL: 'w2_player_control',
  PLAYER_STATUS: 'w2_player_status',
  PLAYER_STOP: 'w2_player_stop',
  PLAYER_SURFACE: 'w2_player_surface',
  PLAYER_FULLSCREEN: 'w2_player_fullscreen',
  UPDATE_STATUS: 'w4_update_status',
  UPDATE_CHECK: 'w4_update_check',
  UPDATE_DOWNLOAD: 'w4_update_download',
  UPDATE_INSTALL: 'w4_update_install',
  DIAGNOSTICS_EXPORT: 'w4_export_diagnostics',
})

const UPDATE_PROGRESS_EVENT = 'w4-update-progress'

const ITEM_TYPES = new Set(['movie', 'show', 'season', 'episode'])
const ITEM_SORTS = new Set(['added', 'name', 'year', 'rating'])
const PROGRESS_KEYS = new Set(['file_id', 'position', 'duration'])
const PLAYER_CONTROLS = new Set([
  'pause',
  'play',
  'toggle_pause',
  'seek',
  'volume',
  'subtitle',
])
const SURFACE_LIMIT = 16_384
const ARTWORK_KINDS = new Set(['poster', 'backdrop', 'still'])
const NON_AUTHENTICATED_SESSION_STATES = new Set(['blocked', 'offline'])
const ITEM_QUERY_KEYS = new Set([
  'library_id',
  'type',
  'search',
  'sort',
  'roots',
  'offset',
  'limit',
])
const ARTWORK_NAMESPACE_PATTERN = /^[0-9a-f]{16}$/

export const TAURI_CAPABILITIES = Object.freeze({
  cookieSession: false,
  nativeCommands: true,
  hashHistory: true,
  webPlayer: false,
  nativePlayer: true,
  webFeatures: false,
  adminSettings: false,
  siteContent: false,
  systemInfo: false,
})

function unavailable(operation) {
  throw new PlatformUnavailableError(PLATFORM_KIND.TAURI, operation)
}

function hashPath(path) {
  if (typeof path !== 'string' || !path.startsWith('/') || path.startsWith('//')) {
    throw new TypeError('Tauri navigation path must be an app-relative absolute path')
  }
  return path
}

function positiveInteger(value, field) {
  const parsed = Number(value)
  if (!Number.isInteger(parsed) || parsed <= 0) {
    throw new TypeError(`${field} must be a positive integer`)
  }
  return parsed
}

function artworkRequest(itemId, kind) {
  if (typeof itemId !== 'number' || !Number.isSafeInteger(itemId) || itemId <= 0) {
    throw new TypeError('itemId must be a positive integer')
  }
  if (typeof kind !== 'string' || !ARTWORK_KINDS.has(kind)) {
    throw new TypeError('kind must be poster, backdrop, or still')
  }
  return { itemId, kind }
}

/**
 * A stable, non-secret namespace for the WebView artwork cache. The Rust
 * protocol only validates the shape; the server remains the request authority.
 */
export async function artworkServerNamespace(serverBaseUrl) {
  if (typeof serverBaseUrl !== 'string' || !serverBaseUrl) {
    throw new TypeError('serverBaseUrl must be a non-empty string')
  }
  const subtle = globalThis.crypto?.subtle
  if (!subtle || typeof subtle.digest !== 'function') {
    throw new Error('Web Crypto is required for artwork namespaces')
  }
  const digest = await subtle.digest(
    'SHA-256',
    new TextEncoder().encode(serverBaseUrl),
  )
  return Array.from(new Uint8Array(digest).slice(0, 8), (byte) =>
    byte.toString(16).padStart(2, '0'),
  ).join('')
}

function finiteNumber(value, field) {
  const parsed = Number(value)
  if (!Number.isFinite(parsed)) {
    throw new TypeError(`${field} must be a finite number`)
  }
  return parsed
}

function playbackFileId(value) {
  const parsed = Number(value)
  if (
    typeof value === 'boolean'
    || typeof value === 'string'
    || value == null
    || !Number.isSafeInteger(parsed)
    || parsed <= 0
  ) {
    throw new TypeError('fileId must be a positive integer')
  }
  return parsed
}

function playbackControl(command, value) {
  if (typeof command !== 'string' || !PLAYER_CONTROLS.has(command)) {
    throw new TypeError('Unsupported native playback command')
  }
  if (command === 'seek') {
    if (!Number.isFinite(Number(value)) || Number(value) < 0 || Number(value) > 86_400) {
      throw new TypeError('seek value must be between 0 and 86400 seconds')
    }
    return { command, value: Number(value) }
  }
  if (command === 'volume') {
    if (!Number.isFinite(Number(value)) || Number(value) < 0 || Number(value) > 130) {
      throw new TypeError('volume value must be between 0 and 130')
    }
    return { command, value: Number(value) }
  }
  if (command === 'subtitle') {
    const parsed = Number(value)
    if (!Number.isSafeInteger(parsed) || parsed < 0 || parsed > 64) {
      throw new TypeError('subtitle value must be a track index between 0 and 64')
    }
    return { command, value: parsed }
  }
  if (value != null) {
    throw new TypeError(`${command} does not accept a value`)
  }
  return { command, value: null }
}

function playbackBounds({ x, y, width, height }) {
  const values = { x, y, width, height }
  for (const [field, value] of Object.entries(values)) {
    if (!Number.isInteger(value) || value < 0 || value > SURFACE_LIMIT) {
      throw new TypeError(`${field} must be an integer between 0 and ${SURFACE_LIMIT}`)
    }
  }
  return values
}

/**
 * Rust's mpv backend reports mpv's native 0..130 volume scale. Older native
 * views used a 0..1 scale, so only apply that conversion when the full view
 * is strictly within 0..=1 and at least one displayed value is nonzero.
 */
function normalizeNativePlayback(view) {
  const normalized = normalizePlaybackView(view)
  if (view?.volumeScale !== 'ratio') return normalized
  return { ...normalized, volume: Math.min(130, normalized.volume * 100) }
}

function boundedInteger(value, field, minimum, maximum) {
  const parsed = Number(value)
  if (!Number.isInteger(parsed) || parsed < minimum || parsed > maximum) {
    throw new TypeError(`${field} must be between ${minimum} and ${maximum}`)
  }
  return parsed
}

function nullableBoolean(value, field) {
  if (value == null || value === '') return null
  const normalized = String(value).trim().toLowerCase()
  if (normalized === 'true' || normalized === '1') return true
  if (normalized === 'false' || normalized === '0') return false
  throw new TypeError(`${field} must be true, false, 1, or 0`)
}

function assertNoUnknownKeys(value, allowed, operation) {
  for (const key of Object.keys(value)) {
    if (!allowed.has(key)) {
      throw new TypeError(`Unsupported ${operation} field: ${key}`)
    }
  }
}

function parseApiUrl(rawUrl) {
  if (typeof rawUrl !== 'string') throw new TypeError('API URL must be a string')
  const rawPath = rawUrl.split('?', 1)[0]
  if (!rawPath.startsWith('/api/') || rawPath.includes('..') || rawPath.includes('\\')) {
    throw new TypeError('Tauri API requests must use a fixed /api route')
  }
  return new URL(rawUrl, 'https://frontend.invalid')
}

function resolveItemsQuery(parsed) {
  for (const key of parsed.searchParams.keys()) {
    if (!ITEM_QUERY_KEYS.has(key)) {
      throw new TypeError(`Unsupported item query parameter: ${key}`)
    }
    if (parsed.searchParams.getAll(key).length !== 1) {
      throw new TypeError(`Duplicate item query parameter: ${key}`)
    }
  }
  const libraryId = positiveInteger(parsed.searchParams.get('library_id'), 'library_id')
  const itemType = parsed.searchParams.get('type') || ''
  if (itemType && !ITEM_TYPES.has(itemType)) {
    throw new TypeError('Unsupported item type')
  }
  const sort = parsed.searchParams.get('sort') || ''
  if (sort && !ITEM_SORTS.has(sort)) {
    throw new TypeError('Unsupported item sort')
  }
  const search = parsed.searchParams.get('search') || ''
  if ([...search].length > 200) {
    throw new TypeError('Item search is too long')
  }
  const roots = nullableBoolean(parsed.searchParams.get('roots'), 'roots')
  const offset = parsed.searchParams.get('offset')
  const limit = parsed.searchParams.get('limit')
  return {
    libraryId,
    itemType: itemType || null,
    search: search || null,
    sort: sort || null,
    roots,
    offset: offset == null || offset === '' ? null : boundedInteger(offset, 'offset', 0, 2_147_483_647),
    limit: limit == null || limit === '' ? null : boundedInteger(limit, 'limit', 1, 500),
  }
}

function resolveApiRequest({ method, url, body, headers }) {
  if (headers && Object.keys(headers).length > 0) {
    throw new TypeError('Tauri API requests cannot pass HTTP headers')
  }

  const parsed = parseApiUrl(url)
  const verb = String(method || '').toUpperCase()

  if (verb === 'GET' && parsed.pathname === '/api/home') {
    return { command: TAURI_COMMANDS.HOME_LOAD, args: {} }
  }

  if (verb === 'GET' && parsed.pathname === '/api/libraries') {
    return { command: TAURI_COMMANDS.LIBRARIES_LOAD, args: {} }
  }

  if (verb === 'GET' && parsed.pathname === '/api/items') {
    return { command: TAURI_COMMANDS.ITEMS_LOAD, args: resolveItemsQuery(parsed) }
  }

  const itemMatch = parsed.pathname.match(/^\/api\/items\/([^/]+)$/)
  if (verb === 'GET' && itemMatch) {
    return {
      command: TAURI_COMMANDS.ITEM_LOAD,
      args: { itemId: positiveInteger(decodeURIComponent(itemMatch[1]), 'itemId') },
    }
  }

  if (verb === 'GET' && parsed.pathname === '/api/progress') {
    const fileId = parsed.searchParams.get('file_id')
    if (parsed.searchParams.size > (fileId == null ? 0 : 1)) {
      throw new TypeError('Unsupported progress query parameter')
    }
    return {
      command: TAURI_COMMANDS.PROGRESS_GET,
      args: fileId == null ? {} : { fileId: positiveInteger(fileId, 'fileId') },
    }
  }

  if (verb === 'POST' && parsed.pathname === '/api/progress') {
    if (!body || typeof body !== 'object' || Array.isArray(body)) {
      throw new TypeError('progress_save requires an object body')
    }
    assertNoUnknownKeys(body, PROGRESS_KEYS, 'progress_save')
    return {
      command: TAURI_COMMANDS.PROGRESS_SAVE,
      args: {
        fileId: positiveInteger(body.file_id, 'fileId'),
        position: finiteNumber(body.position, 'position'),
        duration: finiteNumber(body.duration, 'duration'),
      },
    }
  }

  throw new TypeError(`Tauri platform route is not implemented: ${verb} ${parsed.pathname}`)
}

function normalizeCommandError(error) {
  if (error && typeof error === 'object' && typeof error.code === 'string') {
    return new ApiError(
      Number.isInteger(error.status) ? error.status : 0,
      typeof error.message === 'string' ? error.message : 'The native request failed.',
      error.code,
      null,
      {
        action: typeof error.action === 'string' ? error.action : null,
        retryAfterSeconds: Number.isInteger(error.retryAfterSeconds)
          ? error.retryAfterSeconds
          : null,
      },
    )
  }
  return new ApiError(0, 'The native command failed.', 'native_command_failed', null)
}

function noticeError(notice) {
  return new ApiError(
    Number.isInteger(notice?.status) ? notice.status : 0,
    typeof notice?.message === 'string' ? notice.message : 'The native request failed.',
    typeof notice?.code === 'string' ? notice.code : 'native_command_failed',
    null,
    {
      action: typeof notice?.action === 'string' ? notice.action : null,
      retryAfterSeconds: Number.isInteger(notice?.retryAfterSeconds)
        ? notice.retryAfterSeconds
        : null,
    },
  )
}

function authenticatedSession(session) {
  return session?.state === 'authenticated' && session?.user ? session : null
}

function confirmLogoutResult(result) {
  if (!result || typeof result !== 'object' || Array.isArray(result)) {
    throw new ApiError(0, 'The native logout result was not confirmed.', 'logout_unconfirmed')
  }
  if (
    result.ok === false
    || result.sessionCleared === false
    || result.localSessionCleared === false
  ) {
    throw new ApiError(0, 'The protected local session was not cleared.', 'logout_failed')
  }
  // Require an explicit local-cleanup confirmation. Never infer success from a
  // state string or a notice-only degradation.
  const confirmed = result.ok === true
    || result.sessionCleared === true
    || result.localSessionCleared === true
  if (!confirmed) {
    if (result.notice) throw noticeError(result.notice)
    throw new ApiError(0, 'The native logout result was not confirmed.', 'logout_unconfirmed')
  }
  // A remote revocation failure is best-effort once local protected storage is
  // confirmed clear. Preserve the notice for the caller, but do not keep the
  // UI logged in with a session Rust has already deleted.
  return result
}

/**
 * The WebView can only call the fixed command allowlist below. Tokens, HTTP
 * headers, server URLs, and arbitrary request bodies never cross this layer.
 */
export function createTauriPlatform({ invoke = null, listen = null } = {}) {
  let invokeImpl = invoke
  let listenImpl = listen
  let bootstrapState = null
  let hasBootstrapped = false
  let artworkNamespace = ''
  let bootstrapEpoch = 0
  let bootstrapPromise = null

  async function ensureInvoke() {
    if (typeof invokeImpl === 'function') return invokeImpl
    if (!globalThis.__TAURI_INTERNALS__) return null
    try {
      const api = await import('@tauri-apps/api/core')
      if (typeof api.invoke === 'function') {
        invokeImpl = api.invoke
        return invokeImpl
      }
    } catch {
      // Not running inside a Tauri WebView, or the bridge is unavailable.
    }
    return null
  }

  async function ensureListen() {
    if (typeof listenImpl === 'function') return listenImpl
    if (!globalThis.__TAURI_INTERNALS__) return null
    try {
      const api = await import('@tauri-apps/api/event')
      if (typeof api.listen === 'function') {
        listenImpl = api.listen
        return listenImpl
      }
    } catch {
      // The event bridge is optional; download still works without progress.
    }
    return null
  }

  async function call(command, args, operation) {
    const invokeFn = await ensureInvoke()
    if (!invokeFn) unavailable(operation)
    try {
      return await invokeFn(command, args)
    } catch (error) {
      throw normalizeCommandError(error)
    }
  }

  async function bootstrap() {
    if (hasBootstrapped) return bootstrapState
    if (!bootstrapPromise) {
      const epoch = bootstrapEpoch
      bootstrapPromise = (async () => {
        const state = await call(TAURI_COMMANDS.BOOTSTRAP, {}, 'init')
        if (epoch !== bootstrapEpoch) return null
        const namespace = await artworkNamespaceFor(state)
        if (epoch !== bootstrapEpoch) return null
        bootstrapState = state
        artworkNamespace = namespace
        hasBootstrapped = true
        return state
      })()
    }
    const pending = bootstrapPromise
    try {
      return await pending
    } finally {
      if (bootstrapPromise === pending) bootstrapPromise = null
    }
  }

  async function artworkNamespaceFor(state) {
    const serverBaseUrl = state?.server?.baseUrl
    if (typeof serverBaseUrl !== 'string' || !serverBaseUrl) return ''
    try {
      const namespace = await artworkServerNamespace(serverBaseUrl)
      return ARTWORK_NAMESPACE_PATTERN.test(namespace) ? namespace : ''
    } catch {
      return ''
    }
  }

  function clearBootstrapState() {
    bootstrapEpoch += 1
    bootstrapPromise = null
    bootstrapState = null
    hasBootstrapped = false
    artworkNamespace = ''
  }

  return {
    kind: PLATFORM_KIND.TAURI,
    historyMode: 'hash',
    capabilities: TAURI_CAPABILITIES,
    player: {
      /**
       * The WebView supplies only a file id. Rust owns ticket acquisition,
       * transport material and the mpv process; no URL or Header crosses this
       * API.
       */
      async open(fileId) {
        return normalizeNativePlayback(await call(
          TAURI_COMMANDS.PLAYER_OPEN,
          { fileId: playbackFileId(fileId) },
          'player.open',
        ))
      },
      async control(command, value) {
        const normalized = playbackControl(command, value)
        return normalizeNativePlayback(await call(
          TAURI_COMMANDS.PLAYER_CONTROL,
          normalized,
          'player.control',
        ))
      },
      async status() {
        return normalizeNativePlayback(
          await call(TAURI_COMMANDS.PLAYER_STATUS, {}, 'player.status'),
        )
      },
      async stop() {
        return normalizeNativePlayback(
          await call(TAURI_COMMANDS.PLAYER_STOP, {}, 'player.stop'),
        )
      },
      async surface(bounds) {
        if (!bounds || typeof bounds !== 'object' || Array.isArray(bounds)) {
          throw new TypeError('surface bounds must be an object')
        }
        return call(
          TAURI_COMMANDS.PLAYER_SURFACE,
          playbackBounds(bounds),
          'player.surface',
        )
      },
      async fullscreen(fullscreen) {
        if (typeof fullscreen !== 'boolean') {
          throw new TypeError('fullscreen must be a boolean')
        }
        return call(
          TAURI_COMMANDS.PLAYER_FULLSCREEN,
          { fullscreen },
          'player.fullscreen',
        )
      },
    },
    artworkUrl(itemId, kind) {
      const artwork = artworkRequest(itemId, kind)
      if (!ARTWORK_NAMESPACE_PATTERN.test(artworkNamespace)) return ''
      return `http://doriya-artwork.localhost/${artworkNamespace}/${artwork.itemId}/${artwork.kind}`
    },
    async init() {
      if (!(await ensureInvoke())) return
      await bootstrap()
    },
    api: {
      async request(request) {
        const route = resolveApiRequest(request)
        return call(route.command, route.args, `api.request:${route.command}`)
      },
    },
    auth: {
      async loadCurrentUser() {
        const state = await bootstrap()
        if (isTerminalSessionError(state?.notice)) throw noticeError(state.notice)
        const user = authenticatedSession(state?.session)?.user
        if (!user) return null
        // Preserve the server's role so the account UI does not mislabel an
        // administrator as a viewer. Authorization still comes from the route
        // capability policy: every admin page remains Web-only in W1.
        return { id: user.id, name: user.name, role: user.role || 'user' }
      },
      async startDeviceAuthorization() {
        return call(TAURI_COMMANDS.DEVICE_START, {}, 'auth.startDeviceAuthorization')
      },
      async pollDeviceAuthorization(flowId) {
        if (typeof flowId !== 'string' || !flowId) {
          throw new TypeError('flowId must be a non-empty string')
        }
        const result = await call(
          TAURI_COMMANDS.DEVICE_POLL,
          { flowId },
          'auth.pollDeviceAuthorization',
        )
        return result
      },
      async openDeviceAuthorizationBrowser() {
        return call(
          TAURI_COMMANDS.DEVICE_OPEN_BROWSER,
          {},
          'auth.openDeviceAuthorizationBrowser',
        )
      },
      async cancelDeviceAuthorization() {
        return call(
          TAURI_COMMANDS.DEVICE_CANCEL,
          {},
          'auth.cancelDeviceAuthorization',
        )
      },
      async logout() {
        const result = confirmLogoutResult(
          await call(TAURI_COMMANDS.AUTH_LOGOUT, {}, 'auth.logout'),
        )
        clearBootstrapState()
        return result
      },
      clearSessionCache() {
        clearBootstrapState()
      },
      async devices() {
        return call(TAURI_COMMANDS.DEVICES, {}, 'auth.devices')
      },
      async revokeDevice(deviceId) {
        if (typeof deviceId !== 'string' || !deviceId || deviceId.includes('/')) {
          throw new TypeError('deviceId must be a non-empty identifier')
        }
        return call(
          TAURI_COMMANDS.DEVICE_REVOKE,
          { deviceId },
          'auth.revokeDevice',
        )
      },
    },
    system: {
      async updateStatus() {
        return normalizeUpdateStatus(await call(
          TAURI_COMMANDS.UPDATE_STATUS,
          {},
          'system.updateStatus',
        ))
      },
      async checkForUpdates() {
        return normalizeUpdateStatus(await call(
          TAURI_COMMANDS.UPDATE_CHECK,
          {},
          'system.checkForUpdates',
        ))
      },
      async downloadUpdate(onProgress = null) {
        let unlisten = null
        if (typeof onProgress === 'function') {
          const listenFn = await ensureListen()
          if (listenFn) {
            unlisten = await listenFn(UPDATE_PROGRESS_EVENT, (event) => {
              const downloaded = Number(event?.payload?.downloaded)
              const total = Number(event?.payload?.total)
              if (
                Number.isSafeInteger(downloaded)
                && Number.isSafeInteger(total)
                && total > 0
                && total <= 512 * 1024 * 1024
                && downloaded >= 0
                && downloaded <= total
              ) {
                onProgress({ downloaded, total })
              }
            })
          }
        }
        try {
          return normalizeUpdateStatus(await call(
            TAURI_COMMANDS.UPDATE_DOWNLOAD,
            {},
            'system.downloadUpdate',
          ))
        } finally {
          if (typeof unlisten === 'function') unlisten()
        }
      },
      async installUpdate(confirmed) {
        if (confirmed !== true) {
          throw new TypeError('installUpdate requires explicit confirmation')
        }
        return call(
          TAURI_COMMANDS.UPDATE_INSTALL,
          { confirmed: true },
          'system.installUpdate',
        )
      },
      async exportDiagnostics() {
        return normalizeDiagnosticsExport(await call(
          TAURI_COMMANDS.DIAGNOSTICS_EXPORT,
          {},
          'system.exportDiagnostics',
        ))
      },
      async session() {
        const cached = bootstrapState?.session
        if (NON_AUTHENTICATED_SESSION_STATES.has(cached?.state)) return cached
        const epoch = bootstrapEpoch
        const result = await call(TAURI_COMMANDS.SESSION, {}, 'system.session')
        if (epoch !== bootstrapEpoch) return bootstrapState?.session || result
        const current = bootstrapState?.session
        if (NON_AUTHENTICATED_SESSION_STATES.has(current?.state)) return current
        const nextState = {
          ...(bootstrapState || {}),
          session: result,
        }
        const namespace = await artworkNamespaceFor(nextState)
        if (epoch !== bootstrapEpoch) return bootstrapState?.session || result
        bootstrapState = nextState
        artworkNamespace = namespace
        hasBootstrapped = true
        return result
      },
      async retrySession() {
        const epoch = bootstrapEpoch
        const result = await call(
          TAURI_COMMANDS.RETRY_SESSION,
          {},
          'system.retrySession',
        )
        if (epoch !== bootstrapEpoch) return bootstrapState?.session || result
        const nextState = {
          ...(bootstrapState || {}),
          session: result,
        }
        const namespace = await artworkNamespaceFor(nextState)
        if (epoch !== bootstrapEpoch) return bootstrapState?.session || result
        bootstrapState = nextState
        artworkNamespace = namespace
        hasBootstrapped = true
        return result
      },
      async setServer(serverUrl) {
        if (typeof serverUrl !== 'string' || !serverUrl) {
          throw new TypeError('serverUrl must be a non-empty string')
        }
        clearBootstrapState()
        const epoch = bootstrapEpoch
        const nextState = await call(
          TAURI_COMMANDS.SET_SERVER,
          { serverUrl },
          'system.setServer',
        )
        if (epoch !== bootstrapEpoch) return bootstrapState
        const nextNamespace = await artworkNamespaceFor(nextState)
        if (epoch !== bootstrapEpoch) return bootstrapState
        bootstrapState = nextState
        artworkNamespace = nextNamespace
        hasBootstrapped = true
        return bootstrapState
      },
    },
    navigation: {
      replace(path) {
        globalThis.location.hash = hashPath(path)
      },
      back() {
        globalThis.history.back()
      },
    },
  }
}
