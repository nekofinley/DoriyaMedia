<script setup>
import { computed, ref, onMounted, onBeforeUnmount } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import AppIcon from '../components/AppIcon.vue'
import AppSettingsDialog from '../components/AppSettingsDialog.vue'
import { platform } from '../platform/index.js'
import { isTerminalSessionError } from '../platform/contract.js'
import { loadMe, resetAuth } from '../auth.js'
import {
  createDeviceAuthorizationPoller,
  sanitizeDesktopRedirect,
} from '../deviceAuth.js'

const route = useRoute()
const router = useRouter()
const serverUrl = ref('')
const stage = ref('server')
const authorization = ref(null)
const session = ref(null)
const sessionState = ref('')
const error = ref('')
const busy = ref(false)
const copyStatus = ref('')
const verificationInput = ref(null)
const settingsOpen = ref(false)

const redirectTarget = computed(() => sanitizeDesktopRedirect(route.query.redirect))
const sessionIssue = computed(() => {
  if (sessionState.value === 'offline') {
    return '服务器暂时不可达。已有本机会话被保护，但不会在离线状态下被视为已登录。'
  }
  if (sessionState.value === 'blocked') {
    return '服务器拒绝了当前会话或客户端版本。请重试；若仍失败，请更新客户端或重新连接服务器。'
  }
  return ''
})

function isAuthenticated(value) {
  return value?.state === 'authenticated' && !!value?.user
}

function adoptSession(value) {
  session.value = value || null
  sessionState.value = value?.state || 'signed_out'
  serverUrl.value = value?.serverBaseUrl || serverUrl.value
  return isAuthenticated(value)
}

const poller = createDeviceAuthorizationPoller({
  poll: () => platform.auth.pollDeviceAuthorization(authorization.value?.authorizationId),
  onAuthenticated: async () => {
    try {
      const next = await platform.system.session()
      if (!adoptSession(next)) {
        error.value = '授权已通过，但本机会话尚未完成确认，请重试连接。'
        stage.value = 'ready'
        return
      }
      await finish()
    } catch (e) {
      authorization.value = null
      if (isTerminalSessionError(e)) sessionState.value = 'signed_out'
      else if (e.code === 'network_unavailable' || e.code === 'network_timeout') {
        sessionState.value = 'offline'
      } else {
        sessionState.value = 'blocked'
      }
      error.value = e.message
      stage.value = 'ready'
    }
  },
  onPending: (result) => {
    if (result?.session) adoptSession(result.session)
  },
  onTerminal: (e) => {
    error.value = e.message
    authorization.value = null
    stage.value = 'ready'
  },
  onTransient: (e) => {
    error.value = e.message
  },
})

async function finish() {
  poller.cancel()
  resetAuth()
  const user = await loadMe(true)
  if (!user) {
    stage.value = 'ready'
    error.value = '登录状态未能确认，请重试连接。'
    return
  }
  await router.replace(redirectTarget.value)
}

onMounted(async () => {
  try {
    const current = await platform.system.session()
    if (adoptSession(current)) {
      await finish()
      return
    }
    if (serverUrl.value) {
      stage.value = 'ready'
    }
  } catch (e) {
    error.value = e.message
  }
})

onBeforeUnmount(() => poller.cancel())

async function chooseServer() {
  error.value = ''
  busy.value = true
  try {
    const boot = await platform.system.setServer(serverUrl.value.trim())
    if (adoptSession(boot.session)) {
      await finish()
      return
    }
    stage.value = 'ready'
  } catch (e) {
    error.value = e.message
  } finally {
    busy.value = false
  }
}

async function start() {
  error.value = ''
  copyStatus.value = ''
  busy.value = true
  try {
    const started = await platform.auth.startDeviceAuthorization()
    if (!started?.authorizationId) {
      throw new Error('服务器没有返回有效的设备授权流程')
    }
    authorization.value = started
    stage.value = 'pending'
    await openBrowser()
    poller.start(authorization.value)
  } catch (e) {
    error.value = e.message
  } finally {
    busy.value = false
  }
}

async function openBrowser() {
  try {
    await platform.auth.openDeviceAuthorizationBrowser()
  } catch (e) {
    error.value = `${e.message} 请手动打开下面的地址。`
  }
}

async function cancel() {
  poller.cancel()
  const authorizationId = authorization.value?.authorizationId
  try {
    await platform.auth.cancelDeviceAuthorization()
  } catch {}
  authorization.value = null
  stage.value = 'ready'
  error.value = ''
  copyStatus.value = ''
  if (authorizationId) sessionState.value = session.value?.state || sessionState.value
}

async function retrySession() {
  error.value = ''
  busy.value = true
  try {
    const next = await platform.system.retrySession()
    if (adoptSession(next)) {
      await finish()
      return
    }
    stage.value = serverUrl.value ? 'ready' : 'server'
  } catch (e) {
    if (isTerminalSessionError(e)) {
      sessionState.value = 'signed_out'
      session.value = null
      stage.value = serverUrl.value ? 'ready' : 'server'
    }
    error.value = e.message
  } finally {
    busy.value = false
  }
}

async function copyVerificationUri() {
  const value = authorization.value?.verificationUri
  if (!value) return
  try {
    await navigator.clipboard.writeText(value)
    copyStatus.value = '已复制'
  } catch {
    verificationInput.value?.focus()
    verificationInput.value?.select()
    copyStatus.value = '请按 Ctrl+C 复制'
  }
}
</script>

<template>
  <main class="desktop-login">
    <div class="backdrop"></div>
    <section class="panel">
      <div class="brand">
        <span class="logo"><AppIcon name="play" :size="15" filled /></span>
        <span class="wordmark">Doriya<span>Media</span></span>
        <span class="client">Windows</span>
      </div>

      <div class="copy">
        <span class="eyebrow">NATIVE CLIENT</span>
        <h1>连接你的私人影院</h1>
        <p>令牌只保存在 Windows 内核保护的本机会话中，浏览器负责账号登录和设备授权。</p>
      </div>

      <form v-if="stage === 'server'" class="form" @submit.prevent="chooseServer">
        <label for="server-url">服务器地址</label>
        <input
          id="server-url"
          v-model="serverUrl"
          class="input"
          type="url"
          inputmode="url"
          autocomplete="url"
          placeholder="https://media.example.com"
          :disabled="busy"
          required
        />
        <p class="hint">正式环境必须使用 HTTPS；调试构建仅允许本机回环 HTTP。</p>
        <button class="btn primary lg block" :disabled="busy || !serverUrl.trim()">
          <AppIcon name="wifi" :size="16" />
          {{ busy ? '正在连接…' : '连接服务器' }}
        </button>
      </form>

      <div v-else-if="stage === 'ready'" class="form">
        <div class="server-line">
          <span class="dot"></span>
          <span class="truncate">{{ serverUrl }}</span>
          <button class="linkish" type="button" @click="stage = 'server'">更改</button>
        </div>
        <div v-if="sessionIssue" class="flash warn session-issue">
          <AppIcon name="alert" :size="16" />
          <span>{{ sessionIssue }}</span>
        </div>
        <button
          v-if="sessionIssue"
          class="btn lg block"
          type="button"
          :disabled="busy"
          @click="retrySession"
        >
          <AppIcon name="refresh" :size="16" :class="{ spin: busy }" />
          {{ busy ? '正在重试…' : '重试连接' }}
        </button>
        <button
          v-else
          class="btn primary lg block"
          :disabled="busy"
          @click="start"
        >
          <AppIcon name="user" :size="16" />
          {{ busy ? '正在准备…' : '使用浏览器授权此设备' }}
        </button>
        <p class="hint">不会在应用内输入账号密码，也不会创建浏览器 Cookie 会话。</p>
      </div>

      <div v-else class="form pending">
        <div class="step">
          <span class="step-no">1</span>
          <div>
            <b>在浏览器中确认</b>
            <p>授权页会显示设备名称、平台和客户端版本。</p>
          </div>
        </div>
        <div class="code-box">
          <span>设备代码</span>
          <strong>{{ authorization?.userCode }}</strong>
        </div>
        <div class="url-box">
          <label for="verification-uri">授权地址</label>
          <div class="url-row">
            <input
              id="verification-uri"
              ref="verificationInput"
              class="input"
              :value="authorization?.verificationUri"
              readonly
              @focus="$event.target.select()"
            />
            <button class="btn sm" type="button" @click="copyVerificationUri">
              {{ copyStatus || '复制' }}
            </button>
          </div>
        </div>
        <button class="btn lg block" type="button" @click="openBrowser">
          <AppIcon name="link" :size="16" />
          再次打开授权页
        </button>
        <div class="step">
          <span class="step-no">2</span>
          <div>
            <b>等待授权完成</b>
            <p>应用正在后台轮询，不需要一直停留在此窗口。</p>
          </div>
        </div>
        <button class="linkish cancel" type="button" @click="cancel">取消本次授权</button>
      </div>

      <div v-if="error" class="flash err">
        <AppIcon name="alert" :size="16" />
        {{ error }}
      </div>

      <footer>
        <AppIcon name="lock" :size="13" />
        DPAPI CurrentUser · 无 Web Cookie · 无通用网络桥
        <button class="settings-link" type="button" @click="settingsOpen = true">应用设置</button>
      </footer>
    </section>
  </main>
  <AppSettingsDialog v-model:open="settingsOpen" />
</template>

<style scoped>
.desktop-login {
  position: relative;
  min-height: 100dvh;
  display: grid;
  place-items: center;
  overflow: hidden;
  padding: clamp(20px, 4vw, 64px);
  background: #07080b;
}
.backdrop {
  position: absolute;
  inset: -10%;
  background:
    radial-gradient(42% 52% at 78% 18%, rgba(240, 169, 46, 0.2), transparent 67%),
    radial-gradient(44% 62% at 16% 82%, rgba(68, 106, 255, 0.18), transparent 68%),
    linear-gradient(145deg, #11141b 0%, #07080b 58%, #0b0c10 100%);
  transform: rotate(-2deg) scale(1.04);
}
.backdrop::after {
  content: "";
  position: absolute;
  inset: 0;
  opacity: 0.32;
  background-image:
    linear-gradient(rgba(255,255,255,.045) 1px, transparent 1px),
    linear-gradient(90deg, rgba(255,255,255,.045) 1px, transparent 1px);
  background-size: 64px 64px;
  mask-image: radial-gradient(60% 60% at 50% 45%, #000, transparent 78%);
}
.panel {
  position: relative;
  width: min(100%, 580px);
  padding: clamp(26px, 5vw, 54px);
  border: 1px solid rgba(255,255,255,.12);
  border-radius: 28px 8px 28px 8px;
  background: linear-gradient(160deg, rgba(24,27,35,.96), rgba(10,11,15,.97));
  box-shadow: 0 40px 110px rgba(0,0,0,.56);
  backdrop-filter: blur(26px);
}
.brand { display: flex; align-items: center; gap: 10px; margin-bottom: clamp(34px, 6vh, 60px); }
.logo {
  width: 34px; height: 34px; display: grid; place-items: center;
  border-radius: 11px; color: #171004;
  background: linear-gradient(145deg, #ffd37a, #e79a20);
}
.wordmark { font-weight: 800; letter-spacing: -.025em; }
.wordmark span { color: var(--brand); }
.client {
  margin-left: auto; padding: 4px 9px;
  border: 1px solid rgba(255,255,255,.14); border-radius: 999px;
  color: var(--text-3); font-size: 11px; letter-spacing: .08em; text-transform: uppercase;
}
.copy { margin-bottom: 28px; }
.eyebrow { color: var(--brand); font-size: 11px; font-weight: 750; letter-spacing: .18em; }
h1 { margin: 9px 0 10px; font-size: clamp(28px, 4vw, 42px); line-height: 1.08; letter-spacing: -.045em; }
.copy p { margin: 0; color: var(--text-3); line-height: 1.75; }
.form { display: flex; flex-direction: column; gap: 12px; }
label { color: var(--text-2); font-size: var(--fs-13); font-weight: 650; }
.hint { margin: 0 0 6px; color: var(--text-4); font-size: var(--fs-12); line-height: 1.65; }
.server-line {
  display: flex; align-items: center; gap: 9px;
  padding: 13px 14px; margin-bottom: 14px;
  border: 1px solid var(--line-1); border-radius: 12px; background: rgba(255,255,255,.025);
  color: var(--text-3); font-size: var(--fs-13);
}
.dot { width: 7px; height: 7px; flex: none; border-radius: 50%; background: #54d18a; box-shadow: 0 0 0 4px rgba(84,209,138,.11); }
.server-line .truncate { min-width: 0; flex: 1; }
.step { display: flex; gap: 13px; padding: 6px 0; }
.step-no {
  display: grid; place-items: center; flex: none;
  width: 26px; height: 26px; border-radius: 50%;
  color: var(--brand); background: var(--brand-tint); font: 700 12px var(--font-display);
}
.step b { display: block; margin-bottom: 3px; font-size: var(--fs-14); }
.step p { margin: 0; color: var(--text-4); font-size: var(--fs-12); line-height: 1.55; }
.code-box {
  display: flex; align-items: center; justify-content: space-between; gap: 16px;
  padding: 20px; margin: 15px 0;
  border: 1px solid rgba(240,169,46,.25); border-radius: 16px;
  background: linear-gradient(135deg, rgba(240,169,46,.1), rgba(240,169,46,.02));
}
.code-box span { color: var(--text-3); font-size: var(--fs-12); }
.code-box strong { font: 800 clamp(22px, 4vw, 30px)/1 var(--font-display); letter-spacing: .12em; }
.url-box {
  display: flex;
  flex-direction: column;
  gap: 7px;
}
.url-row { display: flex; gap: 8px; }
.url-row .input { min-width: 0; flex: 1; font-size: var(--fs-12); }
.url-row .btn { flex: none; white-space: nowrap; }
.session-issue { display: flex; align-items: flex-start; gap: 8px; margin: 0; }
.session-issue svg { flex: none; margin-top: 1px; }
.spin { animation: spin 1s linear infinite; }
@keyframes spin { to { transform: rotate(360deg); } }
.cancel { align-self: center; margin-top: 4px; color: var(--text-4); }
footer {
  display: flex; align-items: center; justify-content: center; gap: 7px;
  margin-top: 30px; padding-top: 18px; border-top: 1px solid var(--line-1);
  color: var(--text-4); font-size: 11px;
}
.settings-link {
  margin-left: 4px;
  color: var(--text-3);
  font-size: 11px;
  text-decoration: underline;
  text-underline-offset: 3px;
}
.settings-link:hover { color: var(--text-1); }
.flash { margin-top: 16px; }
@media (max-width: 560px) {
  .panel { border-radius: 20px 6px 20px 6px; }
  .code-box { align-items: flex-start; flex-direction: column; }
  .url-row { flex-direction: column; }
}
</style>
