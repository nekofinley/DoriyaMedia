<script setup>
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { api } from '../api.js'
import AppIcon from '../components/AppIcon.vue'
import { normalizePlaybackView, platform } from '../platform/index.js'
import { physicalSurfaceBounds, serializeSurfaceBounds } from '../platform/surface.js'
import { toast } from '../toast.js'

const EMPTY_VIEW = Object.freeze({
  state: 'stopped',
  fileId: 0,
  positionSeconds: 0,
  durationSeconds: 0,
  paused: true,
  volume: 100,
  subtitles: [],
  subtitleErrorCode: null,
  errorCode: null,
})
const STOP_ERROR_MESSAGE = '原生播放器未能确认退出，请关闭窗口后重试。'
const ERROR_MESSAGES = Object.freeze({
  player_backend_unavailable: '原生播放器组件暂不可用，请检查客户端安装。',
  player_not_installed: '未找到受信任的原生播放器组件。',
  player_launch_failed: '原生播放器启动失败。',
  player_process_exited: '原生播放器已退出。',
  player_ipc_timeout: '原生播放器没有及时响应。',
  player_stop_failed: STOP_ERROR_MESSAGE,
  player_media_decode_failed: '媒体解码失败，请重试或返回选择其他版本。',
  player_media_open_timeout: '媒体打开超时，请检查网络后重试。',
  player_media_load_failed: '媒体加载失败，请检查网络后重试。',
  playback_recovery_failed: '系统或网络恢复后未能续播，请点击重试。',
  playback_not_active: '当前没有正在播放的媒体。',
  feature_disabled: '服务器已关闭原生播放功能。',
  ticket_expired: '播放票据已过期，请重试。',
  ticket_revoked: '播放授权已失效，请重新进入播放。',
  unsupported_media: '当前设备不支持此媒体的编码或封装。',
  network_unavailable: '网络不可用，暂时无法开始播放。',
})
const TERMINAL_STATES = new Set(['stopped', 'failed', 'error'])
const POLL_INTERVAL = 1000
const PROGRESS_SAVE_INTERVAL = 5000
const SURFACE_ERROR_CODE = 'surface_bounds_failed'
const SURFACE_ERROR_MESSAGE = '无法定位原生视频画面，请重试。'
const SUBTITLE_MESSAGES = Object.freeze({
  player_subtitle_load_failed: '字幕加载失败，音视频播放不受影响。',
  player_subtitle_unsupported: '当前字幕格式暂不支持切换。',
  player_subtitle_unavailable: '该字幕轨道当前不可用，音视频播放不受影响。',
})

const route = useRoute()
const router = useRouter()
const state = ref({ ...EMPTY_VIEW })
const loading = ref(true)
const actionPending = ref(false)
const error = ref('')
const volumeDraft = ref(100)
const controlsVisible = ref(true)
const surfaceElement = ref(null)
const fullscreen = ref(false)
const surfaceFailure = ref(false)
let disposed = false
let pollTimer = null
let progressTimer = null
let openGeneration = 0
let failureEpoch = 0
let openedFileId = 0
let lastVolumeSent = null
let hideTimer = null
let surfaceObserver = null
let surfaceFrame = null
let lastSurfaceBounds = ''
let surfaceForceSync = false
let surfacePixelRatioQuery = null

const active = computed(() => !TERMINAL_STATES.has(state.value.state))
const playing = computed(() => active.value && state.value.paused === false)
const position = computed(() => finiteOr(state.value.positionSeconds, 0))
const duration = computed(() => finiteOr(state.value.durationSeconds, 0))
const volume = computed(() => finiteOr(state.value.volume, 100))
const progress = computed(() => {
  if (!duration.value) return 0
  return Math.max(0, Math.min(100, (position.value / duration.value) * 100))
})
const statusLabel = computed(() => {
  if (error.value) return '播放不可用'
  if (state.value.state === 'probing') return '正在准备媒体…'
  if (state.value.state === 'opening') return '正在打开播放器…'
  if (state.value.state === 'failed' || state.value.state === 'error') return '播放失败'
  if (state.value.paused) return '已暂停'
  return '正在播放'
})
const errorMessage = computed(() => {
  if (error.value) return error.value
  return ERROR_MESSAGES[state.value.errorCode] || '原生播放暂时不可用，请稍后重试。'
})
const fileId = computed(() => {
  const parsed = Number(route.params.fileId)
  return Number.isSafeInteger(parsed) && parsed > 0 ? parsed : 0
})
const subtitleTracks = computed(() => state.value.subtitles || [])
const selectedSubtitle = computed(() =>
  subtitleTracks.value.find((subtitle) => subtitle.selected) || null,
)
const subtitleWarning = computed(() =>
  SUBTITLE_MESSAGES[state.value.subtitleErrorCode] || '',
)

function finiteOr(value, fallback) {
  const number = Number(value)
  return Number.isFinite(number) ? number : fallback
}

function formatTime(value) {
  const seconds = Math.max(0, Math.floor(finiteOr(value, 0)))
  const hours = Math.floor(seconds / 3600)
  const minutes = Math.floor((seconds % 3600) / 60)
  const rest = String(seconds % 60).padStart(2, '0')
  return hours
    ? `${hours}:${String(minutes).padStart(2, '0')}:${rest}`
    : `${minutes}:${rest}`
}

function normalizeView(view) {
  return normalizePlaybackView(view)
}

function stopPolling() {
  if (pollTimer != null) {
    window.clearInterval(pollTimer)
    pollTimer = null
  }
}

function startPolling() {
  stopPolling()
  pollTimer = window.setInterval(refreshStatus, POLL_INTERVAL)
}

function stopProgressSaving() {
  if (progressTimer != null) {
    window.clearInterval(progressTimer)
    progressTimer = null
  }
}

function saveProgress() {
  const targetFileId = openedFileId
  if (!targetFileId || duration.value <= 0 || position.value <= 0) return
  api.post('/api/progress', {
    file_id: targetFileId,
    position: position.value,
    duration: duration.value,
  }).catch(() => {})
}

function startProgressSaving() {
  stopProgressSaving()
  progressTimer = window.setInterval(saveProgress, PROGRESS_SAVE_INTERVAL)
}

function scheduleHideControls() {
  window.clearTimeout(hideTimer)
  if (!playing.value) return
  hideTimer = window.setTimeout(() => {
    controlsVisible.value = false
  }, 2600)
}

function revealControls() {
  controlsVisible.value = true
  scheduleHideControls()
}

function clearSessionProgressTarget() {
  openedFileId = 0
}

async function settleTerminalState(message = '') {
  saveProgress()
  stopPolling()
  stopProgressSaving()
  clearSessionProgressTarget()
  lastSurfaceBounds = ''
  if (message) error.value = message
  // A failed/ended playback must not leave a native child window above the
  // Vue overlay. Stop is idempotent and destroys the surface on the main thread.
  if (!(await requestStop())) {
    state.value = { ...state.value, state: 'stopped', paused: true }
    error.value = STOP_ERROR_MESSAGE
  }
}

async function failPlayback(message, errorCode = null) {
  const generation = openGeneration
  const failure = ++failureEpoch
  saveProgress()
  stopPolling()
  stopProgressSaving()
  clearSessionProgressTarget()
  lastSurfaceBounds = ''
  // The native child is outside Vue's stacking context and must be destroyed
  // before the error overlay is presented.
  if (!(await requestStop())) {
    state.value = {
      ...state.value,
      state: 'failed',
      paused: true,
      errorCode: 'player_stop_failed',
    }
    error.value = STOP_ERROR_MESSAGE
    return
  }
  if (disposed || generation !== openGeneration || failure !== failureEpoch) return
  state.value = {
    ...state.value,
    state: 'failed',
    paused: true,
    errorCode: errorCode || state.value.errorCode,
  }
  if (message) error.value = message
}

function failSubtitle(message = '', errorCode = 'player_subtitle_load_failed') {
  const generation = openGeneration
  if (disposed || generation !== openGeneration) return
  state.value = {
    ...state.value,
    subtitleErrorCode: errorCode,
  }
  if (message) toast.err(message)
}

function resetSubtitleError() {
  if (!state.value.subtitleErrorCode) return
  state.value = { ...state.value, subtitleErrorCode: null }
}

async function enterSurfaceFailure() {
  if (disposed || surfaceFailure.value) return
  surfaceFailure.value = true
  await failPlayback(SURFACE_ERROR_MESSAGE, SURFACE_ERROR_CODE)
}

async function refreshStatus() {
  const generation = openGeneration
  const failure = failureEpoch
  if (surfaceFailure.value) return
  try {
    const next = normalizeView(await platform.player.status())
    if (
      disposed ||
      generation !== openGeneration ||
      failure !== failureEpoch ||
      surfaceFailure.value
    ) return
    state.value = next
    lastVolumeSent = next.volume
    volumeDraft.value = Math.round(next.volume)
    if (TERMINAL_STATES.has(next.state)) await settleTerminalState()
  } catch (cause) {
    if (
      disposed ||
      generation !== openGeneration ||
      failure !== failureEpoch ||
      surfaceFailure.value
    ) return
    await failPlayback(
      cause?.message || '无法读取原生播放状态。',
      cause?.code || null,
    )
  }
}

async function openCurrentFile() {
  const generation = ++openGeneration
  failureEpoch += 1
  const requestedFileId = fileId.value
  loading.value = true
  stopPolling()
  stopProgressSaving()
  // The route may already point at a new file. Save against the session that
  // was actually opened, never against the route's current fileId.
  saveProgress()
  clearSessionProgressTarget()
  surfaceFailure.value = false
  lastSurfaceBounds = ''
  if (!(await requestStop())) {
    if (disposed || generation !== openGeneration) return
    loading.value = false
    state.value = { ...EMPTY_VIEW, fileId: requestedFileId }
    error.value = STOP_ERROR_MESSAGE
    return
  }
  if (disposed || generation !== openGeneration) return

  state.value = { ...EMPTY_VIEW, fileId: requestedFileId }
  lastVolumeSent = null
  volumeDraft.value = 100
  error.value = ''
  if (!requestedFileId) {
    loading.value = false
    error.value = '播放链接缺少有效的媒体文件。'
    return
  }
  try {
    const next = normalizeView(await platform.player.open(requestedFileId))
    if (disposed || generation !== openGeneration) return
    state.value = next
    lastVolumeSent = next.volume
    volumeDraft.value = Math.round(next.volume)
    if (TERMINAL_STATES.has(next.state)) {
      await settleTerminalState()
      return
    }
    openedFileId = requestedFileId
    // The backend may have accepted an early bounds update before the native
    // surface existed. Invalidate the deduplication key, yield once, then
    // force the newly created surface to receive its current geometry.
    lastSurfaceBounds = ''
    await nextTick()
    if (disposed || generation !== openGeneration) return
    if (!(await sendSurfaceBounds(true, generation))) return
    if (disposed || generation !== openGeneration) return
    if (!TERMINAL_STATES.has(state.value.state)) {
      startPolling()
      startProgressSaving()
    }
  } catch (cause) {
    if (disposed || generation !== openGeneration) return
    clearSessionProgressTarget()
    state.value = { ...EMPTY_VIEW, fileId: requestedFileId }
    error.value = cause?.message || '原生播放器启动失败。'
    await failPlayback(error.value, cause?.code || null)
  } finally {
    if (!disposed && generation === openGeneration) loading.value = false
  }
}

async function control(command, value = null) {
  if (actionPending.value) return null
  const generation = openGeneration
  const failure = failureEpoch
  actionPending.value = true
  error.value = ''
  try {
    const next = normalizeView(await platform.player.control(command, value))
    if (disposed || generation !== openGeneration || failure !== failureEpoch) return null
    state.value = next
    lastVolumeSent = next.volume
    volumeDraft.value = Math.round(next.volume)
    if (TERMINAL_STATES.has(next.state)) await settleTerminalState()
    return next
  } catch (cause) {
    if (
      disposed ||
      generation !== openGeneration ||
      failure !== failureEpoch ||
      surfaceFailure.value
    ) return null
    const message = cause?.message || '原生播放控制失败。'
    if (command === 'subtitle') {
      if (cause?.code === 'playback_not_active') {
        await refreshStatus()
      } else {
        failSubtitle(message, cause?.code || 'player_subtitle_load_failed')
      }
      return null
    }
    error.value = message
    toast.err(error.value)
    await failPlayback(error.value, cause?.code || null)
    return null
  } finally {
    actionPending.value = false
  }
}

async function selectSubtitle(event) {
  const target = Number(event.target.value)
  if (!Number.isSafeInteger(target) || target < 0) {
    event.target.value = selectedSubtitle.value?.id || ''
    return
  }
  resetSubtitleError()
  await control('subtitle', target)
}

function togglePlayback() {
  if (!active.value || actionPending.value) return
  revealControls()
  control('toggle_pause')
}

function seek(value) {
  const target = Math.max(0, Math.min(duration.value || 86_400, Number(value) || 0))
  control('seek', target)
}

function seekBy(delta) {
  seek(position.value + delta)
}

function onSeekInput(event) {
  seek(event.target.value)
}

function setVolume(value) {
  const next = Math.max(0, Math.min(130, Math.round(Number(value) || 0)))
  volumeDraft.value = next
  if (next === lastVolumeSent) return
  lastVolumeSent = next
  control('volume', next)
}

function onVolumeInput(event) {
  setVolume(event.target.value)
}

function onSurfacePointerMove() {
  revealControls()
}

function onKeydown(event) {
  if (event.target instanceof Element && event.target.closest('input, select, textarea, button')) return
  const key = event.key.toLowerCase()
  if (key === ' ' || key === 'k') {
    event.preventDefault()
    togglePlayback()
  } else if (key === 'arrowleft') {
    event.preventDefault()
    seekBy(-10)
  } else if (key === 'arrowright') {
    event.preventDefault()
    seekBy(10)
  } else if (key === 'arrowup') {
    event.preventDefault()
    setVolume(volume.value + 5)
  } else if (key === 'arrowdown') {
    event.preventDefault()
    setVolume(volume.value - 5)
  } else if (key === 'f') {
    event.preventDefault()
    toggleFullscreen()
  } else if (key === 'escape') {
    if (fullscreen.value) {
      setFullscreen(false)
    } else {
      goBack()
    }
  }
}

function requestStop() {
  return Promise.resolve()
    .then(() => platform.player.stop())
    .then(() => true)
    .catch(() => false)
}

function surfacePixelRatio() {
  const ratio = Number(globalThis.devicePixelRatio || 1)
  return Number.isFinite(ratio) && ratio > 0 ? ratio : 1
}

async function sendSurfaceBounds(force = false, generation = openGeneration) {
  surfaceFrame = null
  if (disposed || generation !== openGeneration || !openedFileId || surfaceFailure.value) {
    return false
  }
  if (!surfaceElement.value) {
    await enterSurfaceFailure()
    return false
  }
  const element = surfaceElement.value
  const rect = element.getBoundingClientRect()
  const viewport = {
    width: globalThis.document?.documentElement?.clientWidth || 0,
    height: globalThis.document?.documentElement?.clientHeight || 0,
  }
  // Clip in CSS space, then convert the final edges to physical pixels.
  const bounds = physicalSurfaceBounds(rect, viewport, surfacePixelRatio())
  const serialized = serializeSurfaceBounds(bounds)
  if (!force && serialized === lastSurfaceBounds) return true
  try {
    await platform.player.surface(bounds)
    if (!disposed && generation === openGeneration) lastSurfaceBounds = serialized
    return true
  } catch {
    if (!disposed && generation === openGeneration) await enterSurfaceFailure()
    return false
  }
}

function scheduleSurfaceSync(force = false) {
  if (surfaceFrame != null || disposed || !openedFileId || surfaceFailure.value) return
  surfaceForceSync ||= force
  const generation = openGeneration
  const requestFrame = globalThis.requestAnimationFrame
  if (typeof requestFrame === 'function') {
    surfaceFrame = requestFrame(() => {
      const forced = surfaceForceSync
      surfaceForceSync = false
      void sendSurfaceBounds(forced, generation)
    })
  } else {
    surfaceFrame = globalThis.setTimeout(
      () => {
        const forced = surfaceForceSync
        surfaceForceSync = false
        void sendSurfaceBounds(forced, generation)
      },
      16,
    )
  }
}

function stopPixelRatioWatcher() {
  if (!surfacePixelRatioQuery) return
  if (typeof surfacePixelRatioQuery.removeEventListener === 'function') {
    surfacePixelRatioQuery.removeEventListener('change', onSurfaceViewportChange)
  } else {
    surfacePixelRatioQuery.removeListener?.(onSurfaceViewportChange)
  }
  surfacePixelRatioQuery = null
}

function watchPixelRatio() {
  stopPixelRatioWatcher()
  if (typeof globalThis.matchMedia !== 'function') return
  const ratio = surfacePixelRatio()
  const query = globalThis.matchMedia(`(resolution: ${ratio}dppx)`)
  if (typeof query.addEventListener === 'function') {
    query.addEventListener('change', onSurfaceViewportChange)
  } else {
    query.addListener?.(onSurfaceViewportChange)
  }
  surfacePixelRatioQuery = query
}

function onSurfaceViewportChange() {
  watchPixelRatio()
  scheduleSurfaceSync(true)
}

function onSurfaceScroll() {
  scheduleSurfaceSync(true)
}

async function setFullscreen(value) {
  const generation = openGeneration
  const failure = failureEpoch
  try {
    await platform.player.fullscreen(value)
    if (disposed || generation !== openGeneration || failure !== failureEpoch) return
    fullscreen.value = value
    await nextTick()
    if (disposed || generation !== openGeneration || failure !== failureEpoch) return
    scheduleSurfaceSync(true)
  } catch (cause) {
    if (!disposed && generation === openGeneration && failure === failureEpoch) {
      error.value = cause?.message || '切换全屏失败。'
    }
  }
}

function toggleFullscreen() {
  setFullscreen(!fullscreen.value)
}

async function goBack() {
  if (fullscreen.value) await setFullscreen(false)
  await settleTerminalState()
  router.back()
}

onMounted(() => {
  openCurrentFile()
  surfaceObserver = new ResizeObserver(() => scheduleSurfaceSync(true))
  if (surfaceElement.value) surfaceObserver.observe(surfaceElement.value)
  globalThis.addEventListener('resize', onSurfaceViewportChange)
  globalThis.addEventListener('scroll', onSurfaceScroll, true)
  globalThis.visualViewport?.addEventListener?.('resize', onSurfaceViewportChange)
  globalThis.visualViewport?.addEventListener?.('scroll', onSurfaceViewportChange)
  watchPixelRatio()
  nextTick(scheduleSurfaceSync)
  window.addEventListener('keydown', onKeydown)
  window.addEventListener('mousemove', revealControls)
  scheduleHideControls()
})

watch(fileId, (next, previous) => {
  if (disposed || next === previous) return
  openCurrentFile()
})

onBeforeUnmount(() => {
  saveProgress()
  disposed = true
  openGeneration += 1
  failureEpoch += 1
  stopPolling()
  stopProgressSaving()
  window.clearTimeout(hideTimer)
  surfaceObserver?.disconnect()
  surfaceObserver = null
  globalThis.removeEventListener('resize', onSurfaceViewportChange)
  globalThis.removeEventListener('scroll', onSurfaceScroll, true)
  globalThis.visualViewport?.removeEventListener?.('resize', onSurfaceViewportChange)
  globalThis.visualViewport?.removeEventListener?.('scroll', onSurfaceViewportChange)
  stopPixelRatioWatcher()
  if (surfaceFrame != null && typeof globalThis.cancelAnimationFrame === 'function') {
    globalThis.cancelAnimationFrame(surfaceFrame)
  }
  surfaceFrame = null
  window.removeEventListener('keydown', onKeydown)
  window.removeEventListener('mousemove', revealControls)
  void requestStop()
})
</script>

<template>
    <main class="native-player" @mousemove="onSurfacePointerMove">
    <header class="np-bar">
      <button type="button" class="np-back" aria-label="返回" @click="goBack">
        <AppIcon name="arrowLeft" :size="18" />
        <span>返回</span>
      </button>
      <div class="np-title">
        <strong>{{ statusLabel }}</strong>
        <span v-if="fileId" class="np-file">文件 #{{ fileId }}</span>
      </div>
      <div class="np-status" :class="{ live: playing }">
        <i></i>{{ state.state }}
      </div>
    </header>

    <div class="np-workbench">
      <!-- This rectangle is reserved for the native surface owned by Rust.
           There is deliberately no video element, canvas, iframe, or URL here. -->
      <section ref="surfaceElement" class="np-surface" aria-label="原生视频画面" data-native-surface>
        <div v-if="loading" class="np-overlay">
          <span class="np-spinner"></span>
          <strong>正在准备原生播放</strong>
          <span>读取播放票据并启动受信任的播放器组件…</span>
        </div>
        <div
          v-else-if="error || state.errorCode || state.state === 'failed' || state.state === 'error'"
          class="np-overlay np-error"
        >
          <AppIcon name="alert" :size="28" />
          <strong>{{ statusLabel }}</strong>
           <span v-if="surfaceFailure">
             原生画面位置同步失败，播放器已停止。请检查窗口状态后重试。
           </span>
           <span v-else>{{ errorMessage }}</span>
          <button type="button" class="np-button primary" @click="openCurrentFile">重试</button>
        </div>
        <span class="np-surface-note">Native surface · 16:9</span>
      </section>

      <div class="np-controls" :class="{ hidden: !controlsVisible && playing }">
        <div class="np-timeline">
          <span>{{ formatTime(position) }}</span>
          <div class="np-track">
            <i :style="{ width: `${progress}%` }"></i>
            <input
              type="range" min="0" :max="duration || 0" step="0.5"
              :value="position" :disabled="!active || !duration"
              aria-label="播放进度" @change="onSeekInput"
            />
          </div>
          <span>{{ formatTime(duration) }}</span>
        </div>

        <div class="np-actions">
          <button type="button" class="np-button" :disabled="!active || actionPending" @click="seekBy(-10)">
            <AppIcon name="back10" :size="18" />
            <span>10 秒</span>
          </button>
          <button
            type="button" class="np-button primary np-play"
            :disabled="!active || actionPending" @click="togglePlayback"
          >
            <AppIcon :name="playing ? 'pause' : 'play'" :size="22" :filled="!playing" />
            <span>{{ playing ? '暂停' : '播放' }}</span>
          </button>
          <button type="button" class="np-button" :disabled="!active || actionPending" @click="seekBy(10)">
            <AppIcon name="fwd10" :size="18" />
            <span>10 秒</span>
          </button>

          <button
            type="button" class="np-button np-fullscreen"
            :disabled="!active" @click="toggleFullscreen"
          >
            <AppIcon :name="fullscreen ? 'fullscreenExit' : 'fullscreen'" :size="18" />
            <span>{{ fullscreen ? '退出全屏' : '全屏' }}</span>
          </button>

          <label class="np-volume">
            <AppIcon :name="volume === 0 ? 'volumeMute' : 'volume'" :size="17" />
            <input
              type="range" min="0" max="130" step="1" :value="volumeDraft"
              :disabled="!active" aria-label="音量" @input="onVolumeInput"
            />
            <span>{{ Math.round(volumeDraft) }}</span>
          </label>
          <label v-if="subtitleTracks.length" class="np-subtitles">
            <AppIcon name="subtitles" :size="17" />
            <select
              :value="selectedSubtitle
                ? subtitleTracks.findIndex((subtitle) => subtitle.selected) + 1
                : 0"
              :disabled="!active || actionPending"
              aria-label="字幕"
              @change="selectSubtitle"
            >
              <option value="0">关闭字幕</option>
              <option
                v-for="(subtitle, index) in subtitleTracks"
                :key="subtitle.id"
                :value="index + 1"
                :disabled="Boolean(subtitle.unavailableCode)"
              >
                {{ subtitle.label || subtitle.language || subtitle.id }}
                {{ subtitle.forced ? ' · 强制' : '' }}
                {{ subtitle.unavailableCode ? ' · 不可用' : '' }}
              </option>
            </select>
            <span v-if="subtitleWarning" class="np-subtitle-warning">{{ subtitleWarning }}</span>
          </label>
        </div>
      </div>
    </div>

    <footer class="np-foot">
      <span><AppIcon name="lock" :size="13" /> 播放地址与凭据始终保留在客户端原生层</span>
      <span>进度 {{ progress.toFixed(0) }}%</span>
    </footer>
  </main>
</template>

<style scoped>
.native-player {
  --np-gold: #e4b65d;
  --np-cream: #f3ead9;
  --np-muted: #9b9488;
  min-height: 100dvh;
  display: flex;
  flex-direction: column;
  color: var(--np-cream);
  background:
    radial-gradient(80% 70% at 50% -10%, rgba(228, 182, 93, 0.11), transparent 60%),
    repeating-linear-gradient(90deg, rgba(255, 255, 255, 0.018) 0 1px, transparent 1px 7px),
    #090908;
}
.np-bar {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr) auto;
  align-items: center;
  gap: 18px;
  min-height: 62px;
  padding: 10px clamp(18px, 3vw, 42px);
  border-bottom: 1px solid rgba(228, 182, 93, 0.17);
  background: rgba(14, 13, 11, 0.92);
}
.np-back,
.np-button {
  appearance: none;
  border: 1px solid rgba(243, 234, 217, 0.16);
  border-radius: 999px;
  background: rgba(255, 255, 255, 0.045);
  color: inherit;
  cursor: pointer;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 7px;
  font: inherit;
  transition: border-color 160ms ease, background 160ms ease, opacity 160ms ease;
}
.np-back {
  padding: 8px 14px 8px 10px;
  font-size: 13px;
}
.np-back:hover,
.np-button:hover:not(:disabled) {
  border-color: rgba(228, 182, 93, 0.65);
  background: rgba(228, 182, 93, 0.1);
}
.np-title {
  min-width: 0;
  display: flex;
  align-items: baseline;
  gap: 12px;
}
.np-title strong {
  font-family: Georgia, 'Times New Roman', serif;
  font-size: clamp(16px, 2vw, 21px);
  font-weight: 500;
  letter-spacing: 0.01em;
}
.np-file {
  color: var(--np-muted);
  font-size: 11px;
  letter-spacing: 0.12em;
  text-transform: uppercase;
}
.np-status {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  color: var(--np-muted);
  font-size: 11px;
  letter-spacing: 0.1em;
  text-transform: uppercase;
}
.np-status i {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: currentColor;
}
.np-status.live {
  color: var(--np-gold);
}
.np-workbench {
  width: min(1500px, 100%);
  margin: auto;
  display: flex;
  flex-direction: column;
  gap: 16px;
  padding: clamp(14px, 2.3vw, 30px) clamp(14px, 3vw, 42px);
}
.np-surface {
  position: relative;
  width: 100%;
  aspect-ratio: 16 / 9;
  max-height: calc(100dvh - 220px);
  overflow: hidden;
  border: 1px solid rgba(228, 182, 93, 0.28);
  border-radius: 4px;
  background:
    radial-gradient(60% 70% at 50% 40%, #171510, #030303 75%),
    #030303;
  box-shadow: 0 24px 80px rgba(0, 0, 0, 0.55);
}
.np-surface::before {
  content: '';
  position: absolute;
  inset: 12px;
  border: 1px solid rgba(255, 255, 255, 0.035);
  pointer-events: none;
}
.np-surface-note {
  position: absolute;
  right: 16px;
  bottom: 13px;
  color: rgba(243, 234, 217, 0.25);
  font-size: 10px;
  letter-spacing: 0.13em;
  text-transform: uppercase;
  pointer-events: none;
}
.np-overlay {
  position: absolute;
  inset: 0;
  z-index: 1;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 10px;
  padding: 30px;
  text-align: center;
  background: rgba(3, 3, 3, 0.72);
}
.np-overlay strong {
  font-family: Georgia, 'Times New Roman', serif;
  font-size: 20px;
  font-weight: 500;
}
.np-overlay span {
  max-width: 44ch;
  color: var(--np-muted);
  font-size: 13px;
  line-height: 1.55;
}
.np-spinner {
  width: 23px;
  height: 23px;
  border: 2px solid rgba(228, 182, 93, 0.24);
  border-top-color: var(--np-gold);
  border-radius: 50%;
  animation: np-spin 0.9s linear infinite;
}
.np-error {
  color: #f0b4a6;
}
.np-error strong {
  color: #f7d5ca;
}
.np-button {
  min-height: 36px;
  padding: 0 14px;
  font-size: 12px;
}
.np-button.primary {
  border-color: rgba(228, 182, 93, 0.6);
  background: var(--np-gold);
  color: #15110a;
  font-weight: 650;
}
.np-button:disabled {
  cursor: not-allowed;
  opacity: 0.38;
}
.np-controls {
  display: flex;
  flex-direction: column;
  gap: 13px;
  padding: 15px 17px;
  border: 1px solid rgba(243, 234, 217, 0.12);
  border-radius: 6px;
  background: rgba(18, 17, 14, 0.96);
  transition: opacity 180ms ease, transform 180ms ease;
}
.np-controls.hidden {
  opacity: 0;
  transform: translateY(5px);
  pointer-events: none;
}
.np-timeline {
  display: grid;
  grid-template-columns: 54px minmax(0, 1fr) 54px;
  align-items: center;
  gap: 10px;
  color: var(--np-muted);
  font-size: 11px;
  font-variant-numeric: tabular-nums;
}
.np-timeline > span:last-child {
  text-align: right;
}
.np-track {
  position: relative;
  height: 18px;
  display: flex;
  align-items: center;
}
.np-track::before,
.np-track i {
  content: '';
  position: absolute;
  left: 0;
  height: 3px;
  border-radius: 99px;
}
.np-track::before {
  right: 0;
  background: rgba(243, 234, 217, 0.14);
}
.np-track i {
  background: var(--np-gold);
}
.np-track input {
  position: relative;
  z-index: 1;
  width: 100%;
  margin: 0;
  opacity: 0;
  cursor: pointer;
}
.np-actions {
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 9px;
  flex-wrap: wrap;
}
.np-play {
  min-width: 100px;
}
.np-volume {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  margin-left: 12px;
  color: var(--np-muted);
  font-size: 11px;
}
.np-subtitles {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  color: var(--np-muted);
  font-size: 11px;
}
.np-subtitles select {
  max-width: 190px;
  min-height: 32px;
  border: 1px solid rgba(243, 234, 217, 0.16);
  border-radius: 4px;
  background: #171510;
  color: var(--np-cream);
  font: inherit;
}
.np-subtitle-warning {
  max-width: 220px;
  color: #e9b98f;
  line-height: 1.35;
}
.np-volume input {
  width: min(140px, 18vw);
  accent-color: var(--np-gold);
}
.np-foot {
  display: flex;
  justify-content: space-between;
  gap: 20px;
  padding: 10px clamp(18px, 3vw, 42px) 15px;
  color: rgba(243, 234, 217, 0.42);
  font-size: 10px;
  letter-spacing: 0.04em;
}
.np-foot span:first-child {
  display: inline-flex;
  align-items: center;
  gap: 5px;
}
@keyframes np-spin {
  to { transform: rotate(360deg); }
}
@media (max-width: 720px) {
  .np-bar {
    grid-template-columns: auto minmax(0, 1fr);
  }
  .np-status {
    display: none;
  }
  .np-surface {
    max-height: none;
  }
  .np-actions {
    justify-content: flex-start;
  }
  .np-actions .np-button span {
    display: none;
  }
  .np-volume {
    margin-left: auto;
  }
  .np-volume input {
    width: 92px;
  }
  .np-subtitles {
    width: 100%;
  }
  .np-subtitles select {
    flex: 1;
    max-width: none;
  }
  .np-foot span:first-child {
    display: none;
  }
}
@media (prefers-reduced-motion: reduce) {
  .np-spinner {
    animation: none;
  }
}
</style>
