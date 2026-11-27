import { describe, expect, it, vi } from 'vitest'
import { createAuthController } from '../src/auth.js'
import { createApiClient } from '../src/api.js'
import { ApiError } from '../src/platform/contract.js'

function deferred() {
  let resolve
  let reject
  const promise = new Promise((yes, no) => {
    resolve = yes
    reject = no
  })
  return { promise, resolve, reject }
}

function fakePlatform(overrides = {}) {
  return {
    auth: {
      loadCurrentUser: vi.fn().mockResolvedValue({ id: 1, name: 'viewer', role: 'user' }),
      logout: vi.fn().mockResolvedValue({ ok: true, sessionCleared: true }),
      clearSessionCache: vi.fn(),
      ...overrides.auth,
    },
  }
}

describe('auth invalidation', () => {
  it.each([
    'device_revoked',
    'refresh_token_invalid',
    'refresh_reuse_detected',
    'reauth_required',
  ])('recognizes %s as terminal', async (code) => {
    const platform = fakePlatform()
    const navigate = vi.fn()
    const auth = createAuthController(platform, { navigate })

    await expect(auth.handleAuthFailure(new ApiError(401, code, code))).resolves.toBe(true)
    expect(platform.auth.clearSessionCache).toHaveBeenCalledTimes(1)
    expect(navigate).toHaveBeenCalledWith('/login')
  })

  it('lets the API wrapper invalidate centrally while preserving the original error', async () => {
    const terminal = new ApiError(401, 'device revoked', 'device_revoked')
    const onAuthFailure = vi.fn().mockResolvedValue(true)
    const api = createApiClient({
      api: { request: vi.fn().mockRejectedValue(terminal) },
    }, { onAuthFailure })

    await expect(api.get('/api/home')).rejects.toBe(terminal)
    expect(onAuthFailure).toHaveBeenCalledWith(terminal)
  })

  it('clears the platform cache and navigates once for a terminal error', async () => {
    const platform = fakePlatform()
    const navigate = vi.fn()
    const auth = createAuthController(platform, { navigate })
    const terminal = new ApiError(401, 'device revoked', 'device_revoked')

    await expect(auth.handleAuthFailure(terminal)).resolves.toBe(true)
    await expect(auth.handleAuthFailure(terminal)).resolves.toBe(true)

    expect(platform.auth.clearSessionCache).toHaveBeenCalledTimes(2)
    expect(navigate).toHaveBeenCalledTimes(1)
    expect(navigate).toHaveBeenCalledWith('/login')
    expect(auth.me.value).toBeNull()
    expect(auth.ready.value).toBe(true)
  })

  it('cannot let an in-flight load restore the old user after invalidation', async () => {
    const pending = deferred()
    const platform = fakePlatform({
      auth: { loadCurrentUser: vi.fn().mockReturnValue(pending.promise) },
    })
    const navigate = vi.fn()
    const auth = createAuthController(platform, { navigate })

    const loading = auth.loadMe(true)
    await auth.handleAuthFailure(
      new ApiError(401, 'refresh reuse', 'refresh_reuse_detected'),
    )
    pending.resolve({ id: 1, name: 'stale-viewer', role: 'user' })

    await expect(loading).resolves.toBeNull()
    expect(auth.me.value).toBeNull()
    expect(navigate).toHaveBeenCalledTimes(1)
  })

  it('treats a terminal error raised by loadMe as invalidation', async () => {
    const platform = fakePlatform({
      auth: {
        loadCurrentUser: vi.fn().mockRejectedValue(
          new ApiError(401, 'sign in again', 'reauth_required'),
        ),
      },
    })
    const navigate = vi.fn()
    const auth = createAuthController(platform, { navigate })

    await expect(auth.loadMe(true)).resolves.toBeNull()
    expect(platform.auth.clearSessionCache).toHaveBeenCalledTimes(1)
    expect(navigate).toHaveBeenCalledWith('/login')
  })

  it('leaves ordinary page errors on the page', async () => {
    const ordinary = new ApiError(503, 'library unavailable', 'server_error')
    const platform = fakePlatform({
      auth: { loadCurrentUser: vi.fn().mockRejectedValue(ordinary) },
    })
    const navigate = vi.fn()
    const auth = createAuthController(platform, { navigate })

    await expect(auth.loadMe(true)).resolves.toBeNull()
    await expect(auth.handleAuthFailure(ordinary)).resolves.toBe(false)
    expect(platform.auth.clearSessionCache).not.toHaveBeenCalled()
    expect(navigate).not.toHaveBeenCalled()
  })
})

describe('logout confirmation', () => {
  it('keeps the local user when the platform cannot confirm local cleanup', async () => {
    const platform = fakePlatform({
      auth: {
        logout: vi.fn().mockRejectedValue(
          new ApiError(0, 'local cleanup failed', 'secure_storage_failed'),
        ),
      },
    })
    const navigate = vi.fn()
    const auth = createAuthController(platform, { navigate })
    await auth.loadMe(true)

    await expect(auth.logout()).rejects.toMatchObject({ code: 'secure_storage_failed' })
    expect(auth.me.value).toEqual({ id: 1, name: 'viewer', role: 'user' })
    expect(navigate).not.toHaveBeenCalled()
  })

  it('clears local state and navigates only after a confirmed logout', async () => {
    const platform = fakePlatform()
    const navigate = vi.fn()
    const auth = createAuthController(platform, { navigate })
    await auth.loadMe(true)

    await expect(auth.logout()).resolves.toEqual({ ok: true, sessionCleared: true })
    expect(auth.me.value).toBeNull()
    expect(navigate).toHaveBeenCalledWith('/login')
  })
})
