import { ref, computed } from 'vue'
import { isTerminalSessionError } from './platform/contract.js'
import { platform } from './platform/index.js'

/**
 * Shared auth state factory. The router and API client can invalidate the same
 * cache, while an older in-flight load is prevented from restoring a stale user.
 */
export function createAuthController(platformClient, options = {}) {
  const me = ref(null)
  const ready = ref(false)
  const navigate = options.navigate || ((path) => platformClient.navigation.replace(path))

  let generation = 0
  let invalidationIssued = false

  async function clearPlatformCache() {
    try {
      await platformClient.auth.clearSessionCache?.()
    } catch {
      // The in-memory answer is still cleared; Rust owns the durable session.
    }
  }

  async function invalidateSession(error) {
    if (!isTerminalSessionError(error)) return false

    generation += 1
    me.value = null
    ready.value = true
    await clearPlatformCache()
    if (!invalidationIssued) {
      invalidationIssued = true
      navigate('/login')
    }
    return true
  }

  async function loadMe(force = false) {
    if (ready.value && !force) return me.value

    const requestGeneration = generation
    try {
      const user = await platformClient.auth.loadCurrentUser()
      if (requestGeneration !== generation) return me.value
      me.value = user
      ready.value = true
      return me.value
    } catch (error) {
      if (requestGeneration !== generation) return me.value
      me.value = null
      ready.value = true
      if (isTerminalSessionError(error)) await invalidateSession(error)
      return me.value
    }
  }

  function resetAuth() {
    generation += 1
    invalidationIssued = false
    ready.value = false
    me.value = null
  }

  async function logout() {
    const result = await platformClient.auth.logout()
    resetAuth()
    navigate('/login')
    return result
  }

  return {
    me,
    ready,
    isAdmin: computed(() => me.value?.role === 'admin'),
    loadMe,
    resetAuth,
    logout,
    handleAuthFailure: invalidateSession,
  }
}

const auth = createAuthController(platform)

export const me = auth.me
export const ready = auth.ready
export const isAdmin = auth.isAdmin
export const loadMe = auth.loadMe
export const resetAuth = auth.resetAuth
export const logout = auth.logout
export const invalidateSession = auth.handleAuthFailure
