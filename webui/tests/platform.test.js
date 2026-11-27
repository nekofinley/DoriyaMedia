import { describe, expect, it, vi } from 'vitest'
import {
  ApiError,
  createPlatform,
  hasPlayerCapability,
  normalizePlatformKind,
  platform,
  PlatformUnavailableError,
  resolveBuildLayout,
  TAURI_COMMANDS,
} from '../src/platform/index.js'

function jsonResponse(data, status = 200) {
  return new Response(JSON.stringify(data), {
    status,
    headers: { 'Content-Type': 'application/json' },
  })
}

describe('platform selection', () => {
  it('defaults to web and accepts the supported build targets', () => {
    expect(normalizePlatformKind()).toBe('web')
    expect(normalizePlatformKind('')).toBe('web')
    expect(normalizePlatformKind('web')).toBe('web')
    expect(normalizePlatformKind('tauri')).toBe('tauri')
    expect(platform.kind).toBe(normalizePlatformKind(import.meta.env.VITE_APP_PLATFORM))
  })

  it('rejects unsupported and non-build-time selection values', () => {
    expect(() => normalizePlatformKind('desktop')).toThrow(/expected web or tauri/)
    expect(() => normalizePlatformKind('Mozilla/5.0')).toThrow(/expected web or tauri/)
  })

  it('selects the matching history adapter', () => {
    expect(createPlatform('web').historyMode).toBe('web')
    expect(createPlatform('tauri').historyMode).toBe('hash')
  })

  it('exposes exactly one player engine per adapter', () => {
    const web = createPlatform('web')
    const native = createPlatform('tauri')

    expect(web.capabilities.webPlayer).toBe(true)
    expect(web.capabilities.nativePlayer).toBe(false)
    expect(native.capabilities.webPlayer).toBe(false)
    expect(native.capabilities.nativePlayer).toBe(true)
    expect(hasPlayerCapability(web.capabilities)).toBe(true)
    expect(hasPlayerCapability(native.capabilities)).toBe(true)
    expect(hasPlayerCapability({})).toBe(false)
  })

  it('keeps web and Tauri build outputs separate', () => {
    expect(resolveBuildLayout()).toEqual({
      platform: 'web',
      base: '/',
      outDir: '../internal/web/dist',
    })
    expect(resolveBuildLayout('tauri')).toEqual({
      platform: 'tauri',
      base: './',
      outDir: '../clients/windows/dist',
    })
  })
})

describe('Tauri update and diagnostics bridge', () => {
  it('normalizes update state and never forwards URL-like extras', async () => {
    const invoke = vi.fn().mockResolvedValue({
      configured: true,
      currentVersion: '0.1.0',
      channel: 'stable',
      availableVersion: '0.2.0',
      kind: 'upgrade',
      size: 1024,
      staged: false,
      stagedSha256Prefix: null,
      lastCheckedAt: 1234,
      installerUrl: 'https://updates.example.test/secret?token=canary',
      manifestUrl: 'https://updates.example.test/latest.json?token=canary',
    })
    const tauri = createPlatform('tauri', { invoke })

    const status = await tauri.system.updateStatus()
    expect(status).toEqual({
      configured: true,
      currentVersion: '0.1.0',
      channel: 'stable',
      availableVersion: '0.2.0',
      kind: 'upgrade',
      size: 1024,
      staged: false,
      stagedSha256Prefix: null,
      lastCheckedAt: 1234,
    })
    expect(JSON.stringify(status)).not.toContain('http')
    expect(JSON.stringify(status)).not.toContain('canary')
    expect(invoke).toHaveBeenLastCalledWith(TAURI_COMMANDS.UPDATE_STATUS, {})
  })

  it('reports bounded download progress and always unsubscribes', async () => {
    const unlisten = vi.fn()
    const listen = vi.fn(async (_event, handler) => {
      handler({ payload: { downloaded: 5, total: 10 } })
      handler({ payload: { downloaded: 20, total: 10 } })
      handler({ payload: { downloaded: -1, total: 10 } })
      return unlisten
    })
    const invoke = vi.fn().mockResolvedValue({
      configured: true,
      currentVersion: '0.1.0',
      channel: 'stable',
      availableVersion: '0.2.0',
      kind: 'upgrade',
      size: 10,
      staged: true,
      stagedSha256Prefix: 'abcdef123456',
      lastCheckedAt: 1234,
    })
    const tauri = createPlatform('tauri', { invoke, listen })
    const events = []

    const status = await tauri.system.downloadUpdate((progress) => events.push(progress))
    expect(listen).toHaveBeenCalledWith('w4-update-progress', expect.any(Function))
    expect(events).toEqual([{ downloaded: 5, total: 10 }])
    expect(unlisten).toHaveBeenCalledTimes(1)
    expect(status.staged).toBe(true)
    expect(invoke).toHaveBeenLastCalledWith(TAURI_COMMANDS.UPDATE_DOWNLOAD, {})
  })

  it('requires explicit confirmation and validates diagnostics metadata', async () => {
    const invoke = vi.fn()
      .mockResolvedValueOnce(null)
      .mockResolvedValueOnce(null)
    const tauri = createPlatform('tauri', { invoke })

    await expect(tauri.system.installUpdate(false)).rejects.toThrow(/confirmation/)
    expect(invoke).not.toHaveBeenCalled()
    await tauri.system.installUpdate(true)
    expect(invoke).toHaveBeenLastCalledWith(TAURI_COMMANDS.UPDATE_INSTALL, { confirmed: true })

    invoke.mockReset()
    invoke.mockResolvedValue({
      fileName: 'diagnostics-123-abcd.json',
      bytes: 4096,
      sha256: 'b'.repeat(64),
      path: 'C:\\Users\\secret\\diagnostics.json',
    })
    await expect(tauri.system.exportDiagnostics()).resolves.toEqual({
      fileName: 'diagnostics-123-abcd.json',
      bytes: 4096,
      sha256: 'b'.repeat(64),
    })

    invoke.mockResolvedValue({
      fileName: '..\\secret.json',
      bytes: 4096,
      sha256: 'b'.repeat(64),
    })
    await expect(tauri.system.exportDiagnostics()).rejects.toThrow(/invalid result/)
  })

  it('fails closed for update APIs on the Web adapter', async () => {
    const web = createPlatform('web')
    for (const operation of [
      'updateStatus',
      'checkForUpdates',
      'downloadUpdate',
      'installUpdate',
      'exportDiagnostics',
    ]) {
      await expect(web.system[operation]()).rejects.toMatchObject({
        code: 'platform_bridge_unavailable',
      })
    }
  })
})

describe('web platform adapter', () => {
  it('keeps cookie credentials and the existing JSON request shape', async () => {
    const fetchImpl = vi.fn().mockResolvedValue(jsonResponse({ ok: true }))
    const web = createPlatform('web', { fetchImpl })

    await expect(web.api.request({
      method: 'POST',
      url: '/api/example',
      body: { value: 1 },
      headers: { 'X-Test': 'yes' },
    })).resolves.toEqual({ ok: true })

    expect(fetchImpl).toHaveBeenCalledWith('/api/example', {
      method: 'POST',
      credentials: 'include',
      headers: {
        'X-Test': 'yes',
        'Content-Type': 'application/json',
      },
      body: '{"value":1}',
    })
  })

  it('preserves the structured API error envelope', async () => {
    const fetchImpl = vi.fn().mockResolvedValue(jsonResponse({
      error: {
        message: 'access denied',
        code: 'forbidden',
        details: { reason: 'admin_required' },
      },
    }, 403))
    const web = createPlatform('web', { fetchImpl })

    let caught
    try {
      await web.api.request({ method: 'GET', url: '/api/admin' })
    } catch (error) {
      caught = error
    }

    expect(caught).toBeInstanceOf(ApiError)
    expect(caught).toMatchObject({
      status: 403,
      message: 'access denied',
      code: 'forbidden',
      details: { reason: 'admin_required' },
    })
  })

  it('keeps the auth operations behind the high-level adapter', async () => {
    const fetchImpl = vi.fn()
      .mockResolvedValueOnce(jsonResponse({ user: { id: 7, name: 'viewer' } }))
      .mockResolvedValueOnce(jsonResponse({ ok: true }))
    const web = createPlatform('web', { fetchImpl })

    await expect(web.auth.loadCurrentUser()).resolves.toEqual({ id: 7, name: 'viewer' })
    await expect(web.auth.logout()).resolves.toEqual({ ok: true, sessionCleared: true })

    expect(fetchImpl.mock.calls[0][0]).toBe('/api/auth/me')
    expect(fetchImpl.mock.calls[1][0]).toBe('/api/auth/logout')
    expect(fetchImpl.mock.calls[1][1]).toMatchObject({
      method: 'POST',
      credentials: 'include',
      body: '{}',
    })
  })
})

describe('Tauri platform adapter', () => {
  it('fails closed without fetch, invoke, or fabricated session state', async () => {
    const tauri = createPlatform('tauri')

    await expect(tauri.api.request({ method: 'GET', url: '/api/home' }))
      .rejects.toBeInstanceOf(PlatformUnavailableError)
    await expect(tauri.auth.loadCurrentUser())
      .rejects.toMatchObject({ code: 'platform_bridge_unavailable' })
  })

  it('preserves the authenticated account role without opening Web-only admin routes', async () => {
    const invoke = vi.fn().mockResolvedValue({
      session: {
        state: 'authenticated',
        user: { id: 7, name: 'administrator', role: 'admin' },
      },
    })
    const tauri = createPlatform('tauri', { invoke })

    await expect(tauri.auth.loadCurrentUser()).resolves.toEqual({
      id: 7,
      name: 'administrator',
      role: 'admin',
    })
    expect(tauri.capabilities.adminSettings).toBe(false)
    expect(tauri.capabilities.webFeatures).toBe(false)
  })

  it('maps legacy route names to fixed high-level Rust commands', async () => {
    const invoke = vi.fn().mockResolvedValue({})
    const tauri = createPlatform('tauri', { invoke })

    await tauri.api.request({ method: 'GET', url: '/api/home' })
    await tauri.api.request({ method: 'GET', url: '/api/libraries' })
    await tauri.api.request({
      method: 'GET',
      url: '/api/items?library_id=9&type=movie&search=safe&sort=name&roots=1&offset=0&limit=25',
    })
    await tauri.api.request({ method: 'GET', url: '/api/items/42' })
    await tauri.api.request({ method: 'GET', url: '/api/progress?file_id=7' })
    await tauri.api.request({
      method: 'POST',
      url: '/api/progress',
      body: { file_id: 7, position: 12.5, duration: 100 },
    })

    expect(invoke.mock.calls).toEqual([
      [TAURI_COMMANDS.HOME_LOAD, {}],
      [TAURI_COMMANDS.LIBRARIES_LOAD, {}],
      [TAURI_COMMANDS.ITEMS_LOAD, {
        libraryId: 9,
        itemType: 'movie',
        search: 'safe',
        sort: 'name',
        roots: true,
        offset: 0,
        limit: 25,
      }],
      [TAURI_COMMANDS.ITEM_LOAD, { itemId: 42 }],
      [TAURI_COMMANDS.PROGRESS_GET, { fileId: 7 }],
      [TAURI_COMMANDS.PROGRESS_SAVE, { fileId: 7, position: 12.5, duration: 100 }],
    ])
  })

  it('uses fixed auth commands and never forwards headers or arbitrary URLs', async () => {
    const invoke = vi.fn().mockImplementation(async (command) => {
      if (command === TAURI_COMMANDS.AUTH_LOGOUT) {
        return {
          state: 'signed_out',
          localSessionCleared: true,
          remoteRevoked: true,
        }
      }
      return null
    })
    const tauri = createPlatform('tauri', { invoke })

    await tauri.init()
    await tauri.auth.loadCurrentUser()
    await tauri.auth.startDeviceAuthorization()
    await tauri.auth.pollDeviceAuthorization('flow-7')
    await tauri.auth.logout()

    expect(invoke.mock.calls).toEqual([
      [TAURI_COMMANDS.BOOTSTRAP, {}],
      [TAURI_COMMANDS.DEVICE_START, {}],
      [TAURI_COMMANDS.DEVICE_POLL, { flowId: 'flow-7' }],
      [TAURI_COMMANDS.AUTH_LOGOUT, {}],
    ])

    invoke.mockClear()
    await expect(tauri.api.request({
      method: 'GET',
      url: '/api/home',
      headers: { Authorization: 'Bearer forbidden' },
    })).rejects.toThrow(/cannot pass HTTP headers/)
    await expect(tauri.api.request({
      method: 'GET',
      url: '/api/unmapped',
    })).rejects.toThrow(/route is not implemented/)
    await expect(tauri.api.request({
      method: 'GET',
      url: '/api/site',
    })).rejects.toThrow(/route is not implemented/)
    await expect(tauri.api.request({
      method: 'GET',
      url: '/api/system/info',
    })).rejects.toThrow(/route is not implemented/)
    expect(invoke).not.toHaveBeenCalled()
  })

  it('normalizes the real Library roots caller and rejects an open progress body', async () => {
    const invoke = vi.fn().mockResolvedValue({})
    const tauri = createPlatform('tauri', { invoke })
    const callerQuery = new URLSearchParams({
      library_id: '9',
      type: '',
      search: '',
      sort: 'added',
      limit: '500',
      roots: '1',
    })

    await tauri.api.request({ method: 'GET', url: `/api/items?${callerQuery}` })
    expect(invoke).toHaveBeenLastCalledWith(TAURI_COMMANDS.ITEMS_LOAD, {
      libraryId: 9,
      itemType: null,
      search: null,
      sort: 'added',
      roots: true,
      offset: null,
      limit: 500,
    })

    await tauri.api.request({
      method: 'GET',
      url: '/api/items?library_id=9&roots=0',
    })
    expect(invoke.mock.calls.at(-1)[1].roots).toBe(false)

    await expect(tauri.api.request({
      method: 'POST',
      url: '/api/progress',
      body: { file_id: 7, position: 1, duration: 2, ignored: true },
    })).rejects.toThrow(/Unsupported progress_save field: ignored/)
  })

  it('keeps native error action and retry metadata', async () => {
    const invoke = vi.fn().mockRejectedValue({
      code: 'client_upgrade_required',
      message: 'upgrade required',
      status: 426,
      action: 'upgrade',
      retryAfterSeconds: 17,
    })
    const tauri = createPlatform('tauri', { invoke })

    await expect(tauri.api.request({ method: 'GET', url: '/api/home' })).rejects.toMatchObject({
      code: 'client_upgrade_required',
      message: 'upgrade required',
      status: 426,
      action: 'upgrade',
      retryAfterSeconds: 17,
    })
  })

  it('maps fixed W2 player commands without exposing transport material', async () => {
    const invoke = vi.fn().mockResolvedValue({
      state: 'playing',
      fileId: 7,
      positionSeconds: 12.5,
      durationSeconds: 120,
      paused: false,
      volume: 80,
    })
    const tauri = createPlatform('tauri', { invoke })

    await expect(tauri.player.open(7)).resolves.toMatchObject({ state: 'playing' })
    await tauri.player.control('pause')
    await tauri.player.control('play')
    await tauri.player.control('toggle_pause')
    await tauri.player.control('seek', 30)
    await tauri.player.control('volume', 80)
    await tauri.player.control('subtitle', 1)
    await tauri.player.status()
    await tauri.player.surface({ x: 1, y: 2, width: 640, height: 360 })
    await tauri.player.fullscreen(true)
    await tauri.player.stop()

    expect(invoke.mock.calls).toEqual([
      [TAURI_COMMANDS.PLAYER_OPEN, { fileId: 7 }],
      [TAURI_COMMANDS.PLAYER_CONTROL, { command: 'pause', value: null }],
      [TAURI_COMMANDS.PLAYER_CONTROL, { command: 'play', value: null }],
      [TAURI_COMMANDS.PLAYER_CONTROL, { command: 'toggle_pause', value: null }],
      [TAURI_COMMANDS.PLAYER_CONTROL, { command: 'seek', value: 30 }],
      [TAURI_COMMANDS.PLAYER_CONTROL, { command: 'volume', value: 80 }],
      [TAURI_COMMANDS.PLAYER_CONTROL, { command: 'subtitle', value: 1 }],
      [TAURI_COMMANDS.PLAYER_STATUS, {}],
      [TAURI_COMMANDS.PLAYER_SURFACE, { x: 1, y: 2, width: 640, height: 360 }],
      [TAURI_COMMANDS.PLAYER_FULLSCREEN, { fullscreen: true }],
      [TAURI_COMMANDS.PLAYER_STOP, {}],
    ])
    for (const [command, args] of invoke.mock.calls) {
      expect(command).toMatch(/^w2_player_(open|control|status|surface|fullscreen|stop)$/)
      expect(args).not.toHaveProperty('url')
      expect(args).not.toHaveProperty('headers')
      expect(args).not.toHaveProperty('ticketId')
    }
  })

  it('normalizes the current 0..1 player volume into the UI percent domain', async () => {
    const invoke = vi.fn().mockResolvedValue({
      state: 'playing',
      fileId: 7,
      positionSeconds: 4,
      durationSeconds: 120,
      paused: false,
      volume: 0.8,
      unexpectedTransport: 'must-not-survive',
    })
    const tauri = createPlatform('tauri', { invoke })

    await expect(tauri.player.open(7)).resolves.toEqual({
      state: 'playing',
      fileId: 7,
      positionSeconds: 4,
      durationSeconds: 120,
      paused: false,
      volume: 80,
      subtitles: [],
      subtitleErrorCode: null,
      errorCode: null,
    })
  })

  it('validates the W2 player command vocabulary and ranges before invoke', async () => {
    const invoke = vi.fn().mockResolvedValue({})
    const tauri = createPlatform('tauri', { invoke })

    for (const fileId of [0, -1, 1.5, '7', null]) {
      await expect(tauri.player.open(fileId)).rejects.toThrow(/positive integer/)
    }
    await expect(tauri.player.control('restart')).rejects.toThrow(/Unsupported/)
    await expect(tauri.player.control('pause', 1)).rejects.toThrow(/does not accept/)
    await expect(tauri.player.control('seek')).rejects.toThrow(/seek value/)
    await expect(tauri.player.control('seek', 86_401)).rejects.toThrow(/seek value/)
    await expect(tauri.player.control('volume', 131)).rejects.toThrow(/volume value/)
    await expect(tauri.player.control('subtitle', 1.5)).rejects.toThrow(/track index/)
    await expect(tauri.player.control('subtitle', 65)).rejects.toThrow(/track index/)
    await expect(tauri.player.surface({ x: -1, y: 0, width: 10, height: 10 }))
      .rejects.toThrow(/between 0/)
    await expect(tauri.player.surface({ x: 0, y: 0, width: 16_385, height: 10 }))
      .rejects.toThrow(/between 0/)
    await expect(tauri.player.fullscreen('yes')).rejects.toThrow(/boolean/)
    expect(invoke).not.toHaveBeenCalled()
  })

  it('fails closed for native player APIs on the Web adapter', async () => {
    const web = createPlatform('web')

    for (const operation of ['open', 'status', 'stop']) {
      await expect(web.player[operation]()).rejects.toMatchObject({
        code: 'platform_bridge_unavailable',
      })
    }
    await expect(web.player.control('pause')).rejects.toMatchObject({
      code: 'platform_bridge_unavailable',
    })
    await expect(web.player.surface({ x: 0, y: 0, width: 1, height: 1 }))
      .rejects.toMatchObject({ code: 'platform_bridge_unavailable' })
    await expect(web.player.fullscreen(true))
      .rejects.toMatchObject({ code: 'platform_bridge_unavailable' })
  })

  it.each(['blocked', 'offline'])(
    'only treats authenticated sessions as signed in and preserves %s state',
    async (state) => {
      const cached = {
        state,
        serverBaseUrl: 'https://media.example',
        user: { id: 7, name: 'viewer' },
      }
      const invoke = vi.fn().mockResolvedValue({
        session: cached,
        notice: { code: 'client_upgrade_required', message: 'upgrade required' },
      })
      const tauri = createPlatform('tauri', { invoke })

      await expect(tauri.auth.loadCurrentUser()).resolves.toBeNull()
      invoke.mockClear()
      await expect(tauri.system.session()).resolves.toEqual(cached)
      expect(invoke).not.toHaveBeenCalled()
    },
  )

  it('requires local logout confirmation but allows a remote-failure notice', async () => {
    const invoke = vi.fn().mockResolvedValue({
      state: 'signed_out',
      remoteRevoked: false,
      notice: { code: 'network_unavailable', message: 'server unreachable' },
    })
    const tauri = createPlatform('tauri', { invoke })

    await expect(tauri.auth.logout()).rejects.toMatchObject({
      code: 'network_unavailable',
      message: 'server unreachable',
    })

    const degraded = {
      state: 'signed_out',
      localSessionCleared: true,
      remoteRevoked: false,
      notice: { code: 'network_unavailable', message: 'server unreachable' },
    }
    invoke.mockResolvedValue(degraded)
    await expect(tauri.auth.logout()).resolves.toEqual(degraded)

    invoke.mockResolvedValue({ state: 'signed_out', remoteRevoked: true })
    await expect(tauri.auth.logout()).rejects.toMatchObject({ code: 'logout_unconfirmed' })

    invoke.mockResolvedValue({ state: 'signed_out', localSessionCleared: false })
    await expect(tauri.auth.logout()).rejects.toMatchObject({ code: 'logout_failed' })

    invoke.mockResolvedValue({ sessionCleared: true })
    await expect(tauri.auth.logout()).resolves.toEqual({ sessionCleared: true })
  })
})
