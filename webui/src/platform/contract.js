export const PLATFORM_KIND = Object.freeze({
  WEB: 'web',
  TAURI: 'tauri',
})

const SUPPORTED_PLATFORMS = new Set(Object.values(PLATFORM_KIND))
const TERMINAL_SESSION_CODES = new Set([
  'device_revoked',
  'refresh_token_invalid',
  'refresh_reuse_detected',
  'reauth_required',
])

export function normalizePlatformKind(value) {
  const kind = value == null ? '' : String(value).trim().toLowerCase()
  if (!kind) return PLATFORM_KIND.WEB
  if (SUPPORTED_PLATFORMS.has(kind)) return kind
  throw new TypeError(`Unsupported VITE_APP_PLATFORM "${value}"; expected web or tauri`)
}

export function resolveBuildLayout(value) {
  const kind = normalizePlatformKind(value)
  return kind === PLATFORM_KIND.TAURI
    ? { platform: kind, base: './', outDir: '../clients/windows/dist' }
    : { platform: kind, base: '/', outDir: '../internal/web/dist' }
}

export function isTerminalSessionError(error) {
  const code = typeof error === 'string' ? error : error?.code
  return TERMINAL_SESSION_CODES.has(String(code || ''))
}

export class ApiError extends Error {
  constructor(status, message, code = '', details = null, options = {}) {
    super(message)
    this.name = 'ApiError'
    this.status = status
    this.code = code
    this.details = details
    this.action = options.action ?? null
    this.retryAfterSeconds = options.retryAfterSeconds ?? null
  }
}

export class PlatformUnavailableError extends Error {
  constructor(platformKind, operation) {
    super(`The ${platformKind} platform bridge does not implement ${operation} yet`)
    this.name = 'PlatformUnavailableError'
    this.platform = platformKind
    this.operation = operation
    this.code = 'platform_bridge_unavailable'
  }
}

/**
 * Keep native playback DTOs small and non-secret at the last boundary before
 * Vue state. Unexpected transport-like fields are discarded rather than
 * returned to a component or template.
 */
export function normalizePlaybackView(view) {
  if (!view || typeof view !== 'object' || Array.isArray(view)) {
    throw new Error('The native player returned an invalid state.')
  }
  const numberOr = (value, fallback) => {
    const parsed = Number(value)
    return Number.isFinite(parsed) ? parsed : fallback
  }
  const state = typeof view.state === 'string' && view.state
    ? view.state
    : 'unknown'
  const errorCode = typeof view.errorCode === 'string' && view.errorCode
    ? view.errorCode
    : null
  const terminal = state === 'stopped' || state === 'failed' || state === 'error'
  const rawVolume = numberOr(view.volume, 100)
  const subtitles = Array.isArray(view.subtitles)
    ? view.subtitles
      .filter((subtitle) =>
        subtitle
        && typeof subtitle === 'object'
        && typeof subtitle.id === 'string'
        && subtitle.id,
      )
      .slice(0, 64)
      .map((subtitle) => ({
        id: subtitle.id,
        language: typeof subtitle.language === 'string' ? subtitle.language : '',
        label: typeof subtitle.label === 'string' ? subtitle.label : '',
        default: subtitle.default === true,
        forced: subtitle.forced === true,
        selected: subtitle.selected === true,
        unavailableCode: typeof subtitle.unavailableCode === 'string'
          ? subtitle.unavailableCode
          : null,
      }))
    : []
  return {
    state: errorCode && !terminal ? 'failed' : state,
    fileId: numberOr(view.fileId, 0),
    positionSeconds: Math.max(0, numberOr(view.positionSeconds, 0)),
    durationSeconds: Math.max(0, numberOr(view.durationSeconds, 0)),
    paused: errorCode ? true : view.paused !== false,
    // Rust currently returns mpv's 0..1 volume. The W2 control vocabulary
    // accepts 0..130, so expose a single percent domain to the UI.
    volume: Math.max(0, Math.min(130, rawVolume <= 1.3 ? rawVolume * 100 : rawVolume)),
    subtitles,
    subtitleErrorCode: typeof view.subtitleErrorCode === 'string'
      ? view.subtitleErrorCode
      : null,
    errorCode,
  }
}

/**
 * The updater DTO is deliberately tiny. Rebuild it field-by-field so a
 * manifest/installer URL, query token, signature, or staging path can never
 * reach a Vue component even if a future Rust response adds one.
 */
export function normalizeUpdateStatus(value) {
  if (!value || typeof value !== 'object' || Array.isArray(value)) {
    throw new Error('The updater returned an invalid state.')
  }
  const version = (candidate) =>
    typeof candidate === 'string' && /^\d+\.\d+\.\d+$/.test(candidate)
      ? candidate
      : null
  const kind = value.kind === 'upgrade' || value.kind === 'rollback'
    ? value.kind
    : null
  const size = Number(value.size)
  const checked = Number(value.lastCheckedAt)
  const prefix = typeof value.stagedSha256Prefix === 'string'
    ? value.stagedSha256Prefix.toLowerCase()
    : ''
  return {
    configured: value.configured === true,
    currentVersion: version(value.currentVersion) || '0.0.0',
    channel: typeof value.channel === 'string' ? value.channel.slice(0, 32) : '',
    availableVersion: version(value.availableVersion),
    kind,
    size: Number.isSafeInteger(size) && size > 0 && size <= 512 * 1024 * 1024
      ? size
      : null,
    staged: value.staged === true,
    stagedSha256Prefix: /^[0-9a-f]{12}$/.test(prefix) ? prefix : null,
    lastCheckedAt: Number.isSafeInteger(checked) && checked > 0 ? checked : null,
  }
}

export function normalizeDiagnosticsExport(value) {
  if (!value || typeof value !== 'object' || Array.isArray(value)) {
    throw new Error('The diagnostics exporter returned an invalid result.')
  }
  const fileName = typeof value.fileName === 'string' ? value.fileName : ''
  const bytes = Number(value.bytes)
  const sha256 = typeof value.sha256 === 'string' ? value.sha256.toLowerCase() : ''
  if (
    !fileName
    || fileName.includes('/')
    || fileName.includes('\\')
    || fileName.startsWith('.')
    || !Number.isSafeInteger(bytes)
    || bytes <= 0
    || bytes > 256 * 1024
    || !/^[0-9a-f]{64}$/.test(sha256)
  ) {
    throw new Error('The diagnostics exporter returned an invalid result.')
  }
  return { fileName, bytes, sha256 }
}
