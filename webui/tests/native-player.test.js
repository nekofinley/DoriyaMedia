import { readFileSync } from 'node:fs'
import { compileScript, compileTemplate, parse } from 'vue/compiler-sfc'
import { describe, expect, it } from 'vitest'
import { normalizePlaybackView } from '../src/platform/contract.js'

function source(name) {
  const file = name.includes('/') ? `../src/${name}.js` : `../src/views/${name}.vue`
  return readFileSync(new URL(file, import.meta.url), 'utf8')
}

describe('W2 native player contract', () => {
  it('talks only to the platform player API', () => {
    const native = source('NativePlayer')

    expect(native).toContain('platform.player.open(requestedFileId)')
    expect(native).toContain('platform.player.status()')
    expect(native).toContain('platform.player.control(command, value)')
    expect(native).toContain('platform.player.stop()')
    expect(native).not.toMatch(/\bfetch\s*\(/)
    expect(native).not.toContain('/api/play')
    expect(native).not.toMatch(/\bhttps?:\/\//)
    expect(native).not.toMatch(/<video|<iframe|<canvas/)
    expect(native).not.toMatch(/\b(?:ticketId|transport|headers|sourceUrl)\b/)
  })

  it('keeps its controls outside the Rust-owned video rectangle', () => {
    const native = source('NativePlayer')
    const { descriptor, errors } = parse(native, { filename: 'NativePlayer.vue' })
    expect(errors).toEqual([])

    const surfaceStart = native.indexOf('data-native-surface')
    const controlsStart = native.indexOf('class="np-controls"')
    expect(surfaceStart).toBeGreaterThan(-1)
    expect(controlsStart).toBeGreaterThan(surfaceStart)
    // The surface closes before the transport controls begin.
    expect(native.slice(surfaceStart, controlsStart)).toContain('</section>')
    expect(descriptor.template.ast).toBeTruthy()
  })

  it('compiles the SFC, including the state/error mapping template', () => {
    const native = source('NativePlayer')
    const { descriptor, errors } = parse(native, { filename: 'NativePlayer.vue' })
    expect(errors).toEqual([])

    const script = compileScript(descriptor, {
      id: 'native-player',
      inlineTemplate: false,
    })
    expect(script.content).toContain('ERROR_MESSAGES')

    const template = compileTemplate({
      source: descriptor.template.content,
      filename: 'NativePlayer.vue',
      id: 'native-player',
      compilerOptions: { prefixIdentifiers: false },
    })
    expect(template.errors).toEqual([])
  })

  it('forces a post-open surface sync after nextTick and caches only on success', () => {
    const native = source('NativePlayer')

    expect(native).toContain('physicalSurfaceBounds')
    expect(native).toContain("lastSurfaceBounds = ''")
    expect(native).toContain('await nextTick()')
    expect(native).toContain('await sendSurfaceBounds(true, generation)')
    expect(native).toContain('await platform.player.surface(bounds)')
    expect(native).toContain(
      'if (!disposed && generation === openGeneration) lastSurfaceBounds = serialized',
    )
    expect(native.indexOf('await platform.player.surface(bounds)'))
      .toBeLessThan(native.indexOf(
        'if (!disposed && generation === openGeneration) lastSurfaceBounds = serialized',
      ))
  })

  it('invalidates the pre-open cache and yields before the forced send', () => {
    const native = source('NativePlayer')
    const openStart = native.indexOf('async function openCurrentFile()')
    const openEnd = native.indexOf('\nasync function control(', openStart)
    const open = native.slice(openStart, openEnd)

    expect(open).toMatch(
      /lastSurfaceBounds = ''\s+await nextTick\(\)\s+if \(disposed \|\| generation !== openGeneration\) return\s+if \(!\(await sendSurfaceBounds\(true, generation\)\)\) return/,
    )
  })

  it('stores progress against the file session that actually opened', () => {
    const native = source('NativePlayer')
    const saveStart = native.indexOf('function saveProgress()')
    const saveEnd = native.indexOf('\nfunction startProgressSaving()', saveStart)
    const save = native.slice(saveStart, saveEnd)
    const openStart = native.indexOf('async function openCurrentFile()')
    const openEnd = native.indexOf('\nasync function control(', openStart)
    const open = native.slice(openStart, openEnd)

    expect(save).toContain('const targetFileId = openedFileId')
    expect(save).toContain('file_id: targetFileId')
    expect(save).not.toContain('fileId.value')
    expect(open).toContain('const requestedFileId = fileId.value')
    expect(open.indexOf('saveProgress()')).toBeLessThan(open.indexOf('clearSessionProgressTarget()'))
    expect(open.indexOf('clearSessionProgressTarget()')).toBeLessThan(open.indexOf('await requestStop()'))
    expect(open.indexOf('await requestStop()')).toBeLessThan(
      open.indexOf('platform.player.open(requestedFileId)'),
    )
    expect(open.indexOf('platform.player.open(requestedFileId)')).toBeLessThan(
      open.indexOf('openedFileId = requestedFileId'),
    )
  })

  it('watches route file changes and reopens without the router key', () => {
    const native = source('NativePlayer')
    const watchStart = native.indexOf('watch(fileId,')
    const watchEnd = native.indexOf('\nonBeforeUnmount(', watchStart)
    const routeWatch = native.slice(watchStart, watchEnd)

    expect(native).toContain("import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'")
    expect(routeWatch).toContain('if (disposed || next === previous) return')
    expect(routeWatch).toContain('openCurrentFile()')
  })

  it('turns surface failures into a stopped, retryable UI state', () => {
    const native = source('NativePlayer')
    const boundsStart = native.indexOf('async function sendSurfaceBounds(')
    const boundsEnd = native.indexOf('\nfunction scheduleSurfaceSync()', boundsStart)
    const bounds = native.slice(boundsStart, boundsEnd)
    const failureStart = native.indexOf('async function failPlayback(')
    const failureEnd = native.indexOf('\nasync function refreshStatus()', failureStart)
    const failure = native.slice(failureStart, failureEnd)

    expect(native).toContain("const SURFACE_ERROR_MESSAGE = '无法定位原生视频画面，请重试。'")
    expect(bounds).toContain(
      'if (!disposed && generation === openGeneration) await enterSurfaceFailure()',
    )
    expect(bounds).not.toMatch(/catch\s*\{\s*return false\s*\}/)
    expect(failure).toContain("state: 'failed'")
    expect(failure).toContain('await requestStop()')
    expect(native).toMatch(
      /v-else-if="error \|\| state\.errorCode \|\| state\.state === 'failed' \|\| state\.state === 'error'"[\s\S]*openCurrentFile/,
    )
  })

  it('does not present terminal state until the native stop is acknowledged', () => {
    const native = source('NativePlayer')
    const failureStart = native.indexOf('async function failPlayback(')
    const failureEnd = native.indexOf('\nasync function enterSurfaceFailure(', failureStart)
    const failure = native.slice(failureStart, failureEnd)
    const settleStart = native.indexOf('async function settleTerminalState(')
    const settleEnd = failureStart
    const settle = native.slice(settleStart, settleEnd)
    const stopStart = native.indexOf('function requestStop()')
    const stopEnd = native.indexOf('\nfunction surfacePixelRatio()', stopStart)
    const stop = native.slice(stopStart, stopEnd)

    expect(stop).toContain('.then(() => true)')
    expect(stop).toContain('.catch(() => false)')
    expect(stop).not.toContain('.catch(() => null)')
    expect(settle.indexOf('await requestStop()')).toBeLessThan(
      settle.indexOf("state.value = { ...state.value, state: 'stopped'"),
    )
    expect(failure.indexOf('await requestStop()')).toBeLessThan(
      failure.indexOf('state.value = {'),
    )
    expect(failure).toContain("errorCode: 'player_stop_failed'")
    expect(failure).toContain('failure !== failureEpoch')
    expect(failure).not.toContain('openGeneration += 1')
  })

  it('fences same-generation retries with a failure epoch', () => {
    const native = source('NativePlayer')
    const failureStart = native.indexOf('async function failPlayback(')
    const failureEnd = native.indexOf('\nasync function enterSurfaceFailure(', failureStart)
    const failure = native.slice(failureStart, failureEnd)
    const statusStart = native.indexOf('async function refreshStatus()')
    const statusEnd = native.indexOf('\nasync function openCurrentFile()', statusStart)
    const status = native.slice(statusStart, statusEnd)
    const controlStart = native.indexOf('async function control(')
    const controlEnd = native.indexOf('\nfunction togglePlayback()', controlStart)
    const control = native.slice(controlStart, controlEnd)
    const fullscreenStart = native.indexOf('async function setFullscreen(')
    const fullscreenEnd = native.indexOf('\nfunction toggleFullscreen()', fullscreenStart)
    const fullscreen = native.slice(fullscreenStart, fullscreenEnd)

    expect(native).toContain('let failureEpoch = 0')
    expect(native).toContain('failureEpoch += 1')
    expect(failure).toContain('const failure = ++failureEpoch')
    expect(failure).toContain('failure !== failureEpoch')
    expect(status).toContain('const failure = failureEpoch')
    expect(status).toContain('failure !== failureEpoch')
    expect(control).toContain('failure !== failureEpoch')
    expect(fullscreen).toContain('failure !== failureEpoch')
  })

  it('treats subtitle control failures as local, non-fatal errors', () => {
    const native = source('NativePlayer')
    const controlStart = native.indexOf('async function control(')
    const controlEnd = native.indexOf('\nfunction togglePlayback()', controlStart)
    const control = native.slice(controlStart, controlEnd)
    const subtitleStart = control.indexOf("if (command === 'subtitle') {")
    const subtitleEnd = control.indexOf('return null', subtitleStart)
    const subtitleBranch = control.slice(subtitleStart, subtitleEnd)

    expect(native).toContain("player_subtitle_unavailable: '该字幕轨道当前不可用，音视频播放不受影响。'")
    expect(subtitleStart).toBeGreaterThan(-1)
    expect(subtitleBranch).toContain('failSubtitle(')
    expect(subtitleBranch).not.toContain('failPlayback(')
    expect(subtitleBranch).toContain("cause?.code === 'playback_not_active'")
    expect(subtitleBranch).toContain('await refreshStatus()')
    expect(native).toContain('function resetSubtitleError()')
    expect(native.indexOf('resetSubtitleError()')).toBeLessThan(
      native.indexOf("await control('subtitle', target)"),
    )
    expect(control.indexOf("if (command === 'subtitle') {"))
      .toBeLessThan(control.indexOf('await failPlayback('))
  })

  it('declares constants used by the initial error table before that table', () => {
    const native = source('NativePlayer')
    const stopStart = native.indexOf("const STOP_ERROR_MESSAGE =")
    const errorStart = native.indexOf('const ERROR_MESSAGES = Object.freeze({')

    expect(stopStart).toBeGreaterThan(-1)
    expect(stopStart).toBeLessThan(errorStart)
  })

  it('refuses to open a new session when the previous stop is unconfirmed', () => {
    const native = source('NativePlayer')
    const openStart = native.indexOf('async function openCurrentFile()')
    const openEnd = native.indexOf('\nasync function control(', openStart)
    const open = native.slice(openStart, openEnd)
    const stopGuard = open.indexOf('if (!(await requestStop())) {')

    expect(stopGuard).toBeGreaterThan(-1)
    expect(stopGuard).toBeLessThan(open.indexOf('platform.player.open(requestedFileId)'))
    expect(open).toContain('error.value = STOP_ERROR_MESSAGE')
  })

  it('uses the stop result at every cleanup entry point', () => {
    const native = source('NativePlayer')
    const settleStart = native.indexOf('async function settleTerminalState(')
    const settleEnd = native.indexOf('\nasync function failPlayback(', settleStart)
    const settle = native.slice(settleStart, settleEnd)
    const unmountStart = native.indexOf('onBeforeUnmount(')
    const unmount = native.slice(unmountStart)

    expect(settle).not.toMatch(/\bawait\s+(?!requestStop\()/)
    expect(settle).toContain('if (!(await requestStop()))')
    expect(unmount).toContain('requestStop()')
    expect(unmount).toContain('void requestStop()')
  })

  it('routes open failures through stop-before-error and ignores stale surface polling', () => {
    const native = source('NativePlayer')
    const openStart = native.indexOf('async function openCurrentFile()')
    const openEnd = native.indexOf('\nasync function control(', openStart)
    const open = native.slice(openStart, openEnd)
    const statusStart = native.indexOf('async function refreshStatus()')
    const statusEnd = openStart
    const status = native.slice(statusStart, statusEnd)

    expect(open).toContain('await failPlayback(error.value, cause?.code || null)')
    expect(open).not.toContain('state.value = failedView')
    expect(status).toContain('if (surfaceFailure.value) return')
    expect(status).toContain('failure !== failureEpoch')
    expect(status).toMatch(/generation !== openGeneration[\s\S]*surfaceFailure\.value/)
  })

  it('destroys the native surface on terminal status and control results', () => {
    const native = source('NativePlayer')
    const settleStart = native.indexOf('async function settleTerminalState(')
    const settleEnd = native.indexOf('\nasync function failPlayback(', settleStart)
    const settle = native.slice(settleStart, settleEnd)

    expect(settle).toContain('stopPolling()')
    expect(settle).toContain('clearSessionProgressTarget()')
    expect(settle).toContain('await requestStop()')
    expect(native).toMatch(
      /if \(TERMINAL_STATES\.has\(next\.state\)\) await settleTerminalState\(\)/,
    )
  })

  it('deduplicates terminal polling and retries a failed bounds send', () => {
    const native = source('NativePlayer')
    const statusStart = native.indexOf('async function refreshStatus()')
    const statusEnd = native.indexOf('\nasync function openCurrentFile()', statusStart)
    const status = native.slice(statusStart, statusEnd)

    expect(status).toContain('await settleTerminalState()')
    expect(native).toContain('surfaceFailure.value = false')
    expect(native).toContain("const SURFACE_ERROR_MESSAGE = '无法定位原生视频画面，请重试。'")
    expect(native).toMatch(/if \(!\(await sendSurfaceBounds\(true, generation\)\)\) return/)
    expect(native).toMatch(/generation !== openGeneration/)
  })

  it('re-syncs the native surface after DPI, viewport, and fullscreen changes', () => {
    const native = source('NativePlayer')
    const fullscreenStart = native.indexOf('async function setFullscreen(')
    const fullscreenEnd = native.indexOf('\nfunction toggleFullscreen()', fullscreenStart)
    const fullscreen = native.slice(fullscreenStart, fullscreenEnd)

    expect(native).toContain("const query = globalThis.matchMedia(`(resolution: ${ratio}dppx)`)")
    expect(native).toContain("globalThis.addEventListener('resize', onSurfaceViewportChange)")
    expect(native).toContain(
      "globalThis.visualViewport?.addEventListener?.('resize', onSurfaceViewportChange)",
    )
    expect(native).toContain('surfaceForceSync ||= force')
    expect(fullscreen).toContain('await nextTick()')
    expect(fullscreen).toContain('scheduleSurfaceSync(true)')
  })

  it('offers subtitle selection, off, and unavailable-track feedback', () => {
    const native = source('NativePlayer')

    expect(native).toContain('v-if="subtitleTracks.length"')
    expect(native).toContain('<option value="0">关闭字幕</option>')
    expect(native).toContain(':disabled="Boolean(subtitle.unavailableCode)"')
    expect(native).toContain("await control('subtitle', target)")
    expect(native).toContain('playback_recovery_failed:')
  })

  it('keeps the back action from reopening a session that was just stopped', () => {
    const native = source('NativePlayer')
    const backStart = native.indexOf('async function goBack()')
    const backEnd = native.indexOf('\nonMounted(', backStart)
    const back = native.slice(backStart, backEnd)

    expect(back).toContain('await settleTerminalState()')
    expect(back).toContain('router.back()')
  })

  it('maps missing or malformed native state to a stable terminal error', () => {
    const native = source('NativePlayer')

    expect(native).toContain("const TERMINAL_STATES = new Set(['stopped', 'failed', 'error'])")
    expect(native).toContain('volume: 100')
    expect(() => normalizePlaybackView(null)).toThrow(/invalid state/)
    expect(normalizePlaybackView({
      state: 'playing',
      fileId: 7,
      positionSeconds: -3,
      durationSeconds: 120,
      paused: false,
      volume: 175,
      subtitles: [{
        id: 'sub_1',
        language: 'zh',
        label: '中文',
        default: true,
        forced: false,
        selected: true,
        url: 'https://must-not-survive.invalid',
      }],
      subtitleErrorCode: 'player_subtitle_load_failed',
      errorCode: 'player_process_exited',
      ticketId: 'must-not-survive',
    })).toEqual({
      state: 'failed',
      fileId: 7,
      positionSeconds: 0,
      durationSeconds: 120,
      paused: true,
      volume: 130,
      subtitles: [{
        id: 'sub_1',
        language: 'zh',
        label: '中文',
        default: true,
        forced: false,
        selected: true,
        unavailableCode: null,
      }],
      subtitleErrorCode: 'player_subtitle_load_failed',
      errorCode: 'player_process_exited',
    })
    expect(normalizePlaybackView({
      state: 'stale',
      positionSeconds: '12.5',
      volume: '80',
    })).toMatchObject({
      state: 'stale',
      positionSeconds: 12.5,
      volume: 80,
      paused: true,
      subtitles: [],
      subtitleErrorCode: null,
    })
  })
})

describe('Native player route selection', () => {
  it('selects the native chunk at route creation time', () => {
    const routes = readFileSync(new URL('../src/routes.js', import.meta.url), 'utf8')
    expect(routes).toContain("const nativePlayerComponent = () => import('./views/NativePlayer.vue')")
    expect(routes).toContain("const playerComponent = platform.capabilities.nativePlayer === true")
  })
})
