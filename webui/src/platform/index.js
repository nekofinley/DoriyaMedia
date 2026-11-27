import { normalizePlatformKind, PLATFORM_KIND } from './contract.js'
import { createTauriPlatform, TAURI_CAPABILITIES } from './tauri.js'
import { createWebPlatform } from './web.js'

export {
  ApiError,
  isTerminalSessionError,
  normalizePlatformKind,
  PLATFORM_KIND,
  normalizePlaybackView,
  PlatformUnavailableError,
  resolveBuildLayout,
} from './contract.js'
export { artworkServerNamespace, TAURI_COMMANDS } from './tauri.js'
export { TAURI_CAPABILITIES } from './tauri.js'
export { WEB_CAPABILITIES } from './web.js'

/**
 * A route may be provided by either player engine. Both adapters expose the
 * same marker so route guards and navigation callers do not have to inspect
 * platform-specific command names.
 */
export function hasPlayerCapability(capabilities) {
  return (
    capabilities?.webPlayer === true
    || capabilities?.nativePlayer === true
  )
}

export function createPlatform(kind, options = {}) {
  const selected = normalizePlatformKind(kind)
  return selected === PLATFORM_KIND.TAURI
    ? createTauriPlatform(options)
    : createWebPlatform(options)
}

// Vite replaces import.meta.env at build time. This is a build-time platform
// decision, not user-agent detection.
export const platformKind = normalizePlatformKind(import.meta.env.VITE_APP_PLATFORM)
export const platform = createPlatform(platformKind)
