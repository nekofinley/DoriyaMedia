import { createApp } from 'vue'
import App from './App.vue'
import { router } from './router.js'
import { reveal } from './directives/reveal.js'
import { loadSite } from './site/store.js'
import { platform } from './platform/index.js'
import { loadSiteForPlatform } from './bootstrapData.js'
import { toast } from './toast.js'
import './styles.css'
import './site/editor.css'

function renderBootFailure(error) {
  const root = document.querySelector('#app')
  if (!root) return

  const panel = document.createElement('section')
  panel.setAttribute('role', 'alert')
  panel.style.cssText = 'width:min(92vw,520px);padding:28px;border:1px solid rgba(255,255,255,.14);border-radius:16px;background:#11141b;color:#f4f1eb;font:15px/1.6 sans-serif'

  const title = document.createElement('h1')
  title.textContent = 'DoriyaMedia 启动失败'
  title.style.cssText = 'margin:0 0 10px;font-size:22px'

  const message = document.createElement('p')
  message.textContent = error?.message || '应用未能完成初始化。'
  message.style.cssText = 'margin:0 0 20px;color:#b7bdc9;overflow-wrap:anywhere'

  const actions = document.createElement('div')
  actions.style.cssText = 'display:flex;gap:10px;flex-wrap:wrap'

  const retry = document.createElement('button')
  retry.type = 'button'
  retry.textContent = '重试'
  retry.style.cssText = 'padding:10px 18px;border:0;border-radius:8px;background:#f0a92e;color:#171004;font-weight:700;cursor:pointer'
  retry.addEventListener('click', () => globalThis.location.reload())

  const server = document.createElement('button')
  server.type = 'button'
  server.textContent = '服务器设置'
  server.style.cssText = 'padding:10px 18px;border:1px solid rgba(255,255,255,.2);border-radius:8px;background:transparent;color:#f4f1eb;font-weight:700;cursor:pointer'
  server.addEventListener('click', () => {
    if (platform.historyMode === 'hash') {
      globalThis.location.hash = '#/login'
      globalThis.location.reload()
    } else {
      globalThis.location.assign('/login')
    }
  })

  actions.append(retry, server)
  panel.append(title, message, actions)
  root.replaceChildren(panel)
}

async function boot() {
  let initError = null
  try {
    await platform.init()
  } catch (error) {
    // Mounting the interactive login/session recovery path is safer than
    // leaving the pre-boot spinner in place forever.
    initError = error
  }

  // The site's own copy is read before the first paint: the pages render from it,
  // so mounting first would flash the built-in wording and then swap it out. A
  // slow or missing endpoint must not hold the app hostage, hence the deadline.
  const deadline = new Promise((resolve) => setTimeout(resolve, 2500))
  await Promise.race([loadSiteForPlatform(platform, loadSite).catch(() => {}), deadline])

  try {
    createApp(App).use(router).directive('reveal', reveal).mount('#app')
    if (initError) toast.err(`启动检查失败：${initError.message || initError}`, 8000)
  } catch (error) {
    renderBootFailure(error)
  }
}

boot().catch(renderBootFailure)
