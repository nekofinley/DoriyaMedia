import { afterEach, describe, expect, it, vi } from 'vitest'
import { ApiError } from '../src/platform/contract.js'
import {
  createDeviceAuthorizationPoller,
  isTerminalDeviceAuthError,
  sanitizeDesktopRedirect,
} from '../src/deviceAuth.js'

afterEach(() => {
  vi.useRealTimers()
})

describe('DesktopLogin redirects', () => {
  it('keeps application-internal absolute paths', () => {
    expect(sanitizeDesktopRedirect('/item/42?tab=files')).toBe('/item/42?tab=files')
    expect(sanitizeDesktopRedirect('/library/3?type=movie')).toBe('/library/3?type=movie')
  })

  it.each([
    'https://evil.example/',
    '//evil.example/path',
    'javascript:alert(1)',
    '/\\evil.example',
    '/login',
    '/login?redirect=%2Fitem%2F1',
    '',
    null,
  ])('rejects unsafe redirect %s', (value) => {
    expect(sanitizeDesktopRedirect(value)).toBe('/')
  })
})

describe('device authorization polling', () => {
  it.each([
    'authorization_expired',
    'authorization_not_found',
    'authorization_denied',
    'authorization_consumed',
    'invalid_grant',
    'forbidden',
    'feature_disabled',
    'client_upgrade_required',
    'device_revoked',
  ])('stops polling on terminal code %s', async (code) => {
    vi.useFakeTimers()
    const error = new ApiError(400, code, code, null, { action: 'start_new_authorization' })
    expect(isTerminalDeviceAuthError(error)).toBe(true)

    const poll = vi.fn().mockRejectedValue(error)
    const onTerminal = vi.fn()
    const onTransient = vi.fn()
    const poller = createDeviceAuthorizationPoller({
      poll,
      onTerminal,
      onTransient,
    })

    poller.start({ retryAfterSeconds: 3 })
    await vi.advanceTimersByTimeAsync(3000)
    await vi.advanceTimersByTimeAsync(60_000)

    expect(poll).toHaveBeenCalledTimes(1)
    expect(onTerminal).toHaveBeenCalledWith(error)
    expect(onTerminal.mock.calls[0][0]).toBe(error)
    expect(onTransient).not.toHaveBeenCalled()
  })

  it('drops a late authenticated result after cancellation', async () => {
    vi.useFakeTimers()
    let resolvePoll
    const poll = vi.fn().mockReturnValue(new Promise((resolve) => { resolvePoll = resolve }))
    const onAuthenticated = vi.fn()
    const poller = createDeviceAuthorizationPoller({ poll, onAuthenticated })

    poller.start({ retryAfterSeconds: 1 })
    await vi.advanceTimersByTimeAsync(1000)
    poller.cancel()
    resolvePoll({
      state: 'authenticated',
      session: { state: 'authenticated', user: { id: 1, name: 'viewer' } },
    })
    await Promise.resolve()
    await Promise.resolve()

    expect(poll).toHaveBeenCalledTimes(1)
    expect(onAuthenticated).not.toHaveBeenCalled()
  })

  it('does not let an old flow replace a newly started flow', async () => {
    vi.useFakeTimers()
    const pending = []
    const poll = vi.fn().mockImplementation(() => new Promise((resolve) => pending.push(resolve)))
    const onAuthenticated = vi.fn()
    const poller = createDeviceAuthorizationPoller({ poll, onAuthenticated })

    poller.start({ retryAfterSeconds: 1 })
    await vi.advanceTimersByTimeAsync(1000)
    poller.start({ retryAfterSeconds: 1 })
    await vi.advanceTimersByTimeAsync(1000)

    pending[0]({
      state: 'authenticated',
      session: { state: 'authenticated', user: { id: 1 } },
    })
    await Promise.resolve()
    expect(onAuthenticated).not.toHaveBeenCalled()

    pending[1]({
      state: 'authenticated',
      session: { state: 'authenticated', user: { id: 2 } },
    })
    await Promise.resolve()
    expect(onAuthenticated).toHaveBeenCalledTimes(1)
    expect(onAuthenticated.mock.calls[0][0].session.user.id).toBe(2)
  })
})
