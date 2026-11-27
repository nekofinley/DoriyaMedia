import { ApiError, PLATFORM_KIND, PlatformUnavailableError } from './contract.js'

const ARTWORK_KINDS = new Set(['poster', 'backdrop', 'still'])

export const WEB_CAPABILITIES = Object.freeze({
  cookieSession: true,
  nativeCommands: false,
  hashHistory: false,
  webPlayer: true,
  nativePlayer: false,
  webFeatures: true,
  adminSettings: true,
  siteContent: true,
  systemInfo: true,
})

function artworkRequest(itemId, kind) {
  if (typeof itemId !== 'number' || !Number.isSafeInteger(itemId) || itemId <= 0) {
    throw new TypeError('itemId must be a positive integer')
  }
  if (typeof kind !== 'string' || !ARTWORK_KINDS.has(kind)) {
    throw new TypeError('kind must be poster, backdrop, or still')
  }
  return { itemId, kind }
}

function fetchWithDefault(fetchImpl, input, init) {
  if (fetchImpl) return fetchImpl(input, init)
  if (typeof globalThis.fetch !== 'function') {
    throw new Error('The web platform requires fetch')
  }
  return globalThis.fetch(input, init)
}

/**
 * The web adapter intentionally owns the legacy /api transport. Callers keep
 * their existing URL-based signatures while Tauri can map the same logical
 * calls to Rust commands later.
 */
export function createWebPlatform({ fetchImpl = null } = {}) {
  async function request({ method, url, body, headers = {}, signal }) {
    const options = {
      method,
      credentials: 'include',
      headers: { ...(headers || {}) },
    }
    if (body !== undefined) {
      options.headers['Content-Type'] = 'application/json'
      options.body = JSON.stringify(body)
    }
    if (signal) options.signal = signal

    const response = await fetchWithDefault(fetchImpl, url, options)
    const text = await response.text()
    let data = null
    try {
      data = text ? JSON.parse(text) : null
    } catch {
      data = text
    }

    if (!response.ok) {
      const payload = data && data.error
      const message = typeof payload === 'string'
        ? payload
        : payload && typeof payload.message === 'string'
          ? payload.message
          : `HTTP ${response.status}`
      const code = payload && typeof payload.code === 'string' ? payload.code : ''
      const details = payload && payload.details && typeof payload.details === 'object'
        ? payload.details
        : null
      const action = payload && typeof payload.action === 'string'
        ? payload.action
        : details?.action ?? null
      const retryAfterSeconds = Number(
        payload?.retry_after_seconds ?? details?.retry_after_seconds,
      )
      throw new ApiError(response.status, message, code, details, {
        action,
        retryAfterSeconds: Number.isFinite(retryAfterSeconds) ? retryAfterSeconds : null,
      })
    }
    return data
  }

  async function loadCurrentUser() {
    const data = await request({ method: 'GET', url: '/api/auth/me' })
    return data?.user || null
  }

  async function logout() {
    await request({ method: 'POST', url: '/api/auth/logout', body: {} })
    return { ok: true, sessionCleared: true }
  }

  return {
    kind: PLATFORM_KIND.WEB,
    historyMode: 'web',
    capabilities: WEB_CAPABILITIES,
    artworkUrl(itemId, kind) {
      const artwork = artworkRequest(itemId, kind)
      return `/api/img/${artwork.itemId}/${artwork.kind}`
    },
    async init() {},
    api: { request },
    player: {
      async open() {
        throw new PlatformUnavailableError(PLATFORM_KIND.WEB, 'player.open')
      },
      async control() {
        throw new PlatformUnavailableError(PLATFORM_KIND.WEB, 'player.control')
      },
      async status() {
        throw new PlatformUnavailableError(PLATFORM_KIND.WEB, 'player.status')
      },
      async stop() {
        throw new PlatformUnavailableError(PLATFORM_KIND.WEB, 'player.stop')
      },
      async surface() {
        throw new PlatformUnavailableError(PLATFORM_KIND.WEB, 'player.surface')
      },
      async fullscreen() {
        throw new PlatformUnavailableError(PLATFORM_KIND.WEB, 'player.fullscreen')
      },
    },
    auth: {
      loadCurrentUser,
      logout,
      clearSessionCache() {},
    },
    system: {
      async updateStatus() {
        throw new PlatformUnavailableError(PLATFORM_KIND.WEB, 'system.updateStatus')
      },
      async checkForUpdates() {
        throw new PlatformUnavailableError(PLATFORM_KIND.WEB, 'system.checkForUpdates')
      },
      async downloadUpdate() {
        throw new PlatformUnavailableError(PLATFORM_KIND.WEB, 'system.downloadUpdate')
      },
      async installUpdate() {
        throw new PlatformUnavailableError(PLATFORM_KIND.WEB, 'system.installUpdate')
      },
      async exportDiagnostics() {
        throw new PlatformUnavailableError(PLATFORM_KIND.WEB, 'system.exportDiagnostics')
      },
    },
    navigation: {
      replace(path) {
        globalThis.location.assign(path)
      },
      back() {
        globalThis.history.back()
      },
    },
  }
}
