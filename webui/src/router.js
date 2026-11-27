import { createRouter, createWebHashHistory, createWebHistory } from 'vue-router'
import { loadMe } from './auth.js'
import { toast } from './toast.js'
import { site } from './site/store.js'
import { platform } from './platform/index.js'
import { createRoutes } from './routes.js'
import { createAccessGuard } from './routerGuard.js'

const webLoginComponent = () => import('./views/Login.vue')
const desktopLoginComponent = () => import('./views/DesktopLogin.vue')
const loginComponent = platform.kind === 'tauri'
  ? desktopLoginComponent
  : webLoginComponent

export const router = createRouter({
  history: platform.historyMode === 'hash' ? createWebHashHistory() : createWebHistory(),
  routes: createRoutes(loginComponent),
  scrollBehavior(to, from, saved) {
    if (saved) return saved
    if (to.path === from.path) return {}
    return { top: 0 }
  },
})

router.beforeEach(createAccessGuard({
  loadMe,
  capabilities: platform.capabilities,
  onUnsupported: (to) => {
    const required = to.meta?.requiredCapability
    const playerRoute = Array.isArray(required) && required.includes('nativePlayer')
    toast.err(playerRoute ? '当前客户端没有可用的播放器' : '此功能仅在 Web 版提供')
  },
  onForbidden: () => toast.err('需要管理员权限'),
}))

router.afterEach((to) => {
  // The site name is editable from the toolbar, so the tab title follows it.
  const base = site.doc.site.title || 'DoriyaMedia'
  document.title = to.meta.title ? `${to.meta.title} · ${base}` : base
})
