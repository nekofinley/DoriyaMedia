import { readFileSync } from 'node:fs'
import { parse } from 'vue/compiler-sfc'
import { describe, expect, it } from 'vitest'

function read(path) {
  return readFileSync(new URL(path, import.meta.url), 'utf8')
}

describe('W4 native application settings', () => {
  const settings = read('../src/components/AppSettingsDialog.vue')

  it('is a valid SFC and talks only to the platform update API', () => {
    const { errors } = parse(settings, { filename: 'AppSettingsDialog.vue' })
    expect(errors).toEqual([])
    expect(settings).toContain('platform.system.updateStatus()')
    expect(settings).toContain('platform.system.checkForUpdates()')
    expect(settings).toContain('platform.system.downloadUpdate(')
    expect(settings).toContain('platform.system.installUpdate(true)')
    expect(settings).toContain('platform.system.exportDiagnostics()')
    expect(settings).not.toMatch(/\bfetch\s*\(/)
    expect(settings).not.toMatch(/https?:\/\//)
    expect(settings).not.toMatch(/\b(?:installerUrl|manifestUrl|signature|stagingPath)\b/)
  })

  it('shows the unconfigured update state and confirms before install', () => {
    expect(settings).toContain('更新未配置')
    expect(settings).toContain('window.confirm(')
    expect(settings).toContain('SHA-256')
    expect(settings).toContain('Authenticode')
    expect(settings).toContain('导出诊断报告')
    expect(settings).toContain('不包含令牌、Cookie、URL、Header 或媒体路径')
  })

  it('is reachable from the native header without exposing admin settings', () => {
    const header = read('../src/components/AppHeader.vue')
    expect(header).toContain("import AppSettingsDialog from './AppSettingsDialog.vue'")
    expect(header).toContain('v-if="nativeShell" v-model:open="settingsOpen"')
    expect(header).toContain('应用设置')

    const login = read('../src/views/DesktopLogin.vue')
    expect(login).toContain("import AppSettingsDialog from '../components/AppSettingsDialog.vue'")
    expect(login).toContain('<AppSettingsDialog v-model:open="settingsOpen" />')
    expect(login).toContain('应用设置')
  })
})
