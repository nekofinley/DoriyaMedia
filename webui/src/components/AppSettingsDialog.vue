<script setup>
import { ref, watch } from 'vue'
import { me, logout } from '../auth.js'
import { platform } from '../platform/index.js'
import AppIcon from './AppIcon.vue'
import { toast } from '../toast.js'

const props = defineProps({
  open: { type: Boolean, default: false },
})
const emit = defineEmits(['update:open'])

const update = ref(null)
const statusError = ref('')
const updateError = ref('')
const updateNotice = ref('')
const checking = ref(false)
const downloading = ref(false)
const installing = ref(false)
const progress = ref(0)
const progressBytes = ref({ downloaded: 0, total: 0 })

const diagnostics = ref(null)
const diagnosticsBusy = ref(false)
const diagnosticsError = ref('')

function close() { emit('update:open', false) }

watch(() => props.open, (open) => {
  if (!open) {
    progress.value = 0
    progressBytes.value = { downloaded: 0, total: 0 }
    return
  }
  statusError.value = ''
  updateError.value = ''
  updateNotice.value = ''
  diagnosticsError.value = ''
  diagnostics.value = null
  loadStatus()
})

async function loadStatus() {
  try {
    update.value = await platform.system.updateStatus()
    statusError.value = ''
  } catch (error) {
    statusError.value = error.message || '无法读取更新状态'
  }
}

async function checkForUpdates() {
  if (checking.value) return
  checking.value = true
  updateError.value = ''
  updateNotice.value = ''
  try {
    update.value = await platform.system.checkForUpdates()
    updateNotice.value = update.value.availableVersion
      ? `发现可用版本 ${update.value.availableVersion}`
      : '当前已是最新版本'
  } catch (error) {
    updateError.value = error.message || '检查更新失败'
  } finally {
    checking.value = false
  }
}

async function downloadUpdate() {
  if (downloading.value || !update.value?.availableVersion) return
  downloading.value = true
  updateError.value = ''
  updateNotice.value = ''
  progress.value = 0
  progressBytes.value = { downloaded: 0, total: 0 }
  try {
    update.value = await platform.system.downloadUpdate(({ downloaded, total }) => {
      progressBytes.value = { downloaded, total }
      progress.value = total > 0 ? Math.min(1, downloaded / total) : 0
    })
    progress.value = 1
    updateNotice.value = '安装包已下载，并通过 SHA-256 校验'
  } catch (error) {
    updateError.value = error.message || '下载或校验失败'
  } finally {
    downloading.value = false
  }
}

async function installUpdate() {
  if (installing.value || !update.value?.staged) return
  const version = update.value.availableVersion || '新版本'
  const confirmed = window.confirm(
    `将启动 ${version} 的安装程序。安装前会再次校验文件 SHA-256`
    + ' 和 Authenticode 发布者签名（如已配置）。继续吗？',
  )
  if (!confirmed) return
  installing.value = true
  updateError.value = ''
  try {
    await platform.system.installUpdate(true)
    updateNotice.value = '已启动安装程序；请按安装向导完成升级'
    await loadStatus()
  } catch (error) {
    updateError.value = error.message || '启动安装程序失败'
  } finally {
    installing.value = false
  }
}

async function exportDiagnostics() {
  if (diagnosticsBusy.value) return
  diagnosticsBusy.value = true
  diagnosticsError.value = ''
  try {
    diagnostics.value = await platform.system.exportDiagnostics()
    toast.ok('诊断报告已导出')
  } catch (error) {
    diagnosticsError.value = error.message || '诊断导出失败'
  } finally {
    diagnosticsBusy.value = false
  }
}

async function signOut() {
  close()
  try {
    const result = await logout()
    if (result?.notice?.message) {
      toast.info(`本机已退出；服务器撤销未完成：${result.notice.message}`, 5000)
    }
  } catch (error) {
    toast.err(error.message || '退出登录失败，本机会话未确认清除')
  }
}

function formatBytes(bytes) {
  const value = Number(bytes)
  if (!Number.isFinite(value) || value <= 0) return '0 B'
  if (value < 1024) return `${value} B`
  if (value < 1024 * 1024) return `${(value / 1024).toFixed(1)} KiB`
  return `${(value / (1024 * 1024)).toFixed(1)} MiB`
}
</script>

<template>
  <Transition name="modal">
    <div v-if="open" class="modal-mask" @click.self="close">
      <div class="modal app-settings" role="dialog" aria-modal="true" aria-label="应用设置">
        <div class="modal-head">
          <span class="av lg">{{ (me?.name || 'D').slice(0, 1).toUpperCase() }}</span>
          <div class="grow">
            <div class="settings-name">应用设置</div>
            <div class="tiny">{{ me?.name || '本机用户' }} · Windows 客户端</div>
          </div>
          <button class="icon-btn" aria-label="关闭" @click="close">
            <AppIcon name="close" :size="18" />
          </button>
        </div>

        <Transition name="fade">
          <div v-if="statusError" class="flash err">
            <AppIcon name="alert" :size="16" /> {{ statusError }}
          </div>
        </Transition>

        <section class="panel">
          <div class="panel-title">
            <AppIcon name="download" :size="15" />
            <span>应用更新</span>
          </div>

          <div class="row">
            <span class="tiny">当前版本</span>
            <b class="mono">{{ update?.currentVersion || '读取中…' }}</b>
          </div>

          <div v-if="update && !update.configured" class="state">
            <span class="badge warn">更新未配置</span>
            <p>
              此构建没有编译期更新公钥或清单地址，不会联网检查更新。
              请从发布页下载并手动安装新版本。
            </p>
          </div>

          <template v-else-if="update">
            <div class="row">
              <span class="tiny">可用版本</span>
              <span>
                <b class="mono">{{ update.availableVersion || '—' }}</b>
                <span v-if="update.kind" class="badge ok">
                  {{ update.kind === 'rollback' ? '回退' : '升级' }}
                </span>
              </span>
            </div>
            <div v-if="update.size" class="row">
              <span class="tiny">安装包大小</span>
              <span class="mono">{{ formatBytes(update.size) }}</span>
            </div>

            <div class="actions">
              <button class="btn sm" :disabled="checking || downloading || installing" @click="checkForUpdates">
                <AppIcon :name="checking ? 'refresh' : 'search'" :size="14" :class="{ spin: checking }" />
                {{ checking ? '检查中…' : '检查更新' }}
              </button>
              <button
                v-if="update.availableVersion && !update.staged"
                class="btn sm primary"
                :disabled="downloading || installing"
                @click="downloadUpdate"
              >
                <AppIcon :name="downloading ? 'refresh' : 'download'" :size="14" :class="{ spin: downloading }" />
                {{ downloading ? '下载并校验…' : '下载并校验' }}
              </button>
              <button
                v-if="update.staged"
                class="btn sm primary"
                :disabled="installing"
                @click="installUpdate"
              >
                <AppIcon :name="installing ? 'refresh' : 'play'" :size="14" :class="{ spin: installing }" />
                {{ installing ? '正在启动…' : '启动安装程序' }}
              </button>
            </div>

            <div v-if="downloading || progress > 0" class="progress">
              <div class="bar"><span :style="{ width: `${Math.round(progress * 100)}%` }"></span></div>
              <div class="tiny">
                {{ Math.round(progress * 100) }}%
                <template v-if="progressBytes.total">
                  · {{ formatBytes(progressBytes.downloaded) }} / {{ formatBytes(progressBytes.total) }}
                </template>
              </div>
            </div>

            <div v-if="update.staged" class="verified">
              <AppIcon name="check" :size="14" />
              <span>
                已暂存并通过 SHA-256 校验
                <template v-if="update.stagedSha256Prefix">
                  （{{ update.stagedSha256Prefix }}…）
                </template>
              </span>
            </div>
          </template>

          <Transition name="fade">
            <div v-if="updateError" class="flash err mt-3">
              <AppIcon name="alert" :size="15" /> {{ updateError }}
            </div>
          </Transition>
          <Transition name="fade">
            <div v-if="updateNotice" class="flash ok mt-3">
              <AppIcon name="check" :size="15" /> {{ updateNotice }}
            </div>
          </Transition>
        </section>

        <section class="panel">
          <div class="panel-title">
            <AppIcon name="file" :size="15" />
            <span>诊断</span>
          </div>
          <p class="hint">
            导出一份脱敏报告：只包含版本、系统环境、mpv 配置和错误码。
            不包含令牌、Cookie、URL、Header 或媒体路径。
          </p>
          <div class="actions">
            <button class="btn sm" :disabled="diagnosticsBusy" @click="exportDiagnostics">
              <AppIcon :name="diagnosticsBusy ? 'refresh' : 'download'" :size="14" :class="{ spin: diagnosticsBusy }" />
              {{ diagnosticsBusy ? '正在导出…' : '导出诊断报告' }}
            </button>
          </div>
          <div v-if="diagnostics" class="diagnostics">
            <div class="mono">{{ diagnostics.fileName }}</div>
            <div class="tiny">
              {{ formatBytes(diagnostics.bytes) }} · SHA-256
              <span class="mono">{{ diagnostics.sha256.slice(0, 16) }}…</span>
            </div>
          </div>
          <Transition name="fade">
            <div v-if="diagnosticsError" class="flash err mt-3">
              <AppIcon name="alert" :size="15" /> {{ diagnosticsError }}
            </div>
          </Transition>
        </section>

        <div class="settings-foot">
          <button v-if="me" class="btn ghost sm" @click="signOut">
            <AppIcon name="logout" :size="15" /> 退出登录
          </button>
          <span v-else></span>
          <button class="btn sm" @click="close">完成</button>
        </div>
      </div>
    </div>
  </Transition>
</template>

<style scoped>
.app-settings { max-width: 520px; width: 100%; }
.grow { flex: 1; min-width: 0; }
.settings-name { font-size: var(--fs-16); font-weight: 700; margin-bottom: 3px; }
.icon-btn { color: var(--text-4); }
.icon-btn:hover { color: var(--text-1); background: rgba(255, 255, 255, 0.07); }
.panel {
  border-top: 1px solid var(--line-1);
  margin-top: var(--sp-4);
  padding-top: var(--sp-4);
}
.panel-title {
  display: flex;
  align-items: center;
  gap: 7px;
  margin-bottom: var(--sp-3);
  color: var(--text-3);
  font-size: var(--fs-12);
  font-weight: 650;
}
.row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 6px 0;
  color: var(--text-2);
  font-size: var(--fs-12);
}
.row b { color: var(--text-1); font-weight: 650; }
.mono { font-family: var(--font-mono, ui-monospace, SFMono-Regular, Consolas, monospace); }
.state {
  margin-top: var(--sp-2);
  padding: 10px 12px;
  border: 1px solid rgba(240, 169, 46, 0.22);
  border-radius: var(--r-m);
  background: rgba(240, 169, 46, 0.06);
}
.state p { margin: 7px 0 0; color: var(--text-4); font-size: var(--fs-11); line-height: 1.6; }
.actions { display: flex; flex-wrap: wrap; gap: 7px; margin-top: var(--sp-3); }
.progress { margin-top: var(--sp-3); }
.bar {
  height: 6px;
  overflow: hidden;
  border-radius: 999px;
  background: rgba(255, 255, 255, 0.08);
}
.bar span {
  display: block;
  height: 100%;
  border-radius: 999px;
  background: linear-gradient(90deg, var(--brand-2), var(--brand));
  transition: width 160ms linear;
}
.progress .tiny { margin-top: 5px; }
.verified {
  display: flex;
  align-items: center;
  gap: 6px;
  margin-top: 9px;
  color: #9fe0b4;
  font-size: var(--fs-11);
}
.diagnostics {
  margin-top: var(--sp-3);
  padding: 8px 10px;
  border-radius: var(--r-m);
  border: 1px solid var(--line-1);
  background: rgba(255, 255, 255, 0.025);
  color: var(--text-2);
  font-size: var(--fs-12);
  overflow: hidden;
}
.diagnostics .tiny { margin-top: 3px; color: var(--text-4); }
.hint { margin: 0; color: var(--text-4); font-size: var(--fs-11); line-height: 1.6; }
.settings-foot {
  display: flex;
  justify-content: space-between;
  gap: 10px;
  border-top: 1px solid var(--line-1);
  margin-top: var(--sp-4);
  padding-top: var(--sp-3);
}
.spin { animation: spin 1s linear infinite; }
@keyframes spin { to { transform: rotate(360deg); } }
</style>
