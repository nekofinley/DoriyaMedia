<script setup>
import { ref, computed, onMounted } from 'vue'
import { useRoute } from 'vue-router'
import { api } from './api.js'
import { me, loadMe } from './auth.js'
import AppHeader from './components/AppHeader.vue'
import AppFooter from './components/AppFooter.vue'
import SiteToolbar from './components/SiteToolbar.vue'
import ToastHost from './components/ToastHost.vue'
import { ctx } from './site/store.js'
import { loadSystemInfoForPlatform } from './bootstrapData.js'
import { platform } from './platform/index.js'

const route = useRoute()
const version = ref('')

const fullscreen = computed(() => !!route.meta.fullscreen)
const bare = computed(() => route.meta.chrome === false)
const overlay = computed(() => !!route.meta.overlay)

onMounted(async () => {
  // The router guard has usually loaded this already; forcing a read keeps the
  // first paint after a reload honest.
  await loadMe(true)
  if (!me.value) return
  ctx.user = me.value.name || ''
  try {
    // The legacy system-info route is Web-only. Tauri gets its version from
    // bootstrap instead of issuing an unmapped Web request.
    const info = await loadSystemInfoForPlatform(platform, () => api.get('/api/system/info'))
    version.value = info?.version || ''
    ctx.version = version.value
  } catch {}
})
</script>

<template>
  <!-- player: its own chrome, letterbox black, no site header -->
  <div v-if="fullscreen" class="shell fullscreen">
    <router-view />
  </div>

  <!-- login: full-bleed page with its own layout -->
  <div v-else-if="bare" class="shell bare">
    <router-view />
    <ToastHost />
  </div>

  <div v-else class="shell">
    <AppHeader :me="me" :overlay="overlay" />
    <main class="content" :class="{ overlay }">
      <router-view v-slot="{ Component, route: r }">
        <Transition name="page" mode="out-in">
          <component :is="Component" :key="r.path" />
        </Transition>
      </router-view>
    </main>
    <AppFooter :me="me" :version="version" />
    <ToastHost />
  </div>

  <!-- the owner's editing toolbar: admin only, absent on the player -->
  <SiteToolbar />
</template>

<style scoped>
.shell { min-height: 100dvh; display: flex; flex-direction: column; }
.shell.fullscreen { background: #000; }
.shell.bare { display: block; }
.content { flex: 1; }
.content.overlay { margin-top: calc(var(--header-h) * -1); }
.content:not(.overlay) { padding-top: var(--header-h); }
</style>

<style>
/* route transition — quiet, no layout jank */
.page-enter-active { transition: opacity 260ms var(--ease-out), transform 260ms var(--ease-out); }
.page-leave-active { transition: opacity 140ms ease-in; }
.page-enter-from { opacity: 0; transform: translateY(10px); }
.page-leave-to { opacity: 0; }
</style>
