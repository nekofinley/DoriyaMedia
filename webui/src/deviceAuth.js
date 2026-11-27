const TERMINAL_DEVICE_AUTH_CODES = new Set([
  'authorization_expired',
  'authorization_not_found',
  'authorization_denied',
  'authorization_consumed',
  'invalid_grant',
  'forbidden',
  'feature_disabled',
  'client_upgrade_required',
  'device_revoked',
])

export function isTerminalDeviceAuthError(error) {
  const code = typeof error === 'string' ? error : error?.code
  return TERMINAL_DEVICE_AUTH_CODES.has(String(code || ''))
}

/** Accept only an application-internal absolute route. */
export function sanitizeDesktopRedirect(raw, fallback = '/') {
  if (typeof raw !== 'string') return fallback
  const value = raw.trim()
  if (!value || !value.startsWith('/') || value.startsWith('//') || value.includes('\\')) {
    return fallback
  }
  if (/[\u0000-\u001f\u007f]/.test(value)) return fallback

  let parsed
  try {
    parsed = new URL(value, 'https://desktop.invalid')
  } catch {
    return fallback
  }
  if (parsed.origin !== 'https://desktop.invalid') return fallback
  if (!parsed.pathname.startsWith('/') || parsed.pathname.startsWith('//')) return fallback
  if (parsed.pathname === '/login' || parsed.pathname.startsWith('/login/')) return fallback
  return `${parsed.pathname}${parsed.search}${parsed.hash}`
}

/**
 * Poll scheduler with an epoch gate. Rust owns one pending flow, so the epoch
 * prevents a late promise from a cancelled or replaced flow touching the page.
 */
export function createDeviceAuthorizationPoller(callbacks, timers = {}) {
  const setTimeoutFn = timers.setTimeout || globalThis.setTimeout
  const clearTimeoutFn = timers.clearTimeout || globalThis.clearTimeout

  let epoch = 0
  let timer = null
  let activeEpoch = null

  function clearTimer() {
    if (timer != null) clearTimeoutFn(timer)
    timer = null
  }

  function current(candidate) {
    return candidate === epoch
  }

  function schedule(candidate, seconds) {
    if (!current(candidate)) return
    clearTimer()
    const delay = Math.max(1, Number(seconds) || 5) * 1000
    timer = setTimeoutFn(() => {
      timer = null
      void tick(candidate)
    }, delay)
  }

  async function tick(candidate) {
    if (!current(candidate) || activeEpoch === candidate) return
    activeEpoch = candidate
    try {
      const result = await callbacks.poll()
      if (!current(candidate)) return

      const session = result?.session
      if (
        result?.state === 'authenticated'
        && session?.state === 'authenticated'
        && session?.user
      ) {
        epoch += 1
        clearTimer()
        await callbacks.onAuthenticated?.(result)
        return
      }

      await callbacks.onPending?.(result)
      if (current(candidate)) schedule(candidate, result?.retryAfterSeconds)
    } catch (error) {
      if (!current(candidate)) return
      if (isTerminalDeviceAuthError(error)) {
        epoch += 1
        clearTimer()
        await callbacks.onTerminal?.(error)
      } else {
        await callbacks.onTransient?.(error)
        if (current(candidate)) schedule(candidate, error?.retryAfterSeconds)
      }
    } finally {
      if (activeEpoch === candidate) activeEpoch = null
    }
  }

  return {
    start(authorization) {
      epoch += 1
      clearTimer()
      activeEpoch = null
      schedule(epoch, authorization?.retryAfterSeconds)
      return epoch
    },
    cancel() {
      epoch += 1
      clearTimer()
      activeEpoch = null
    },
    isCurrent(candidate) {
      return current(candidate)
    },
  }
}
