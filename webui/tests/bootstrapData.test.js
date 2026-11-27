import { describe, expect, it, vi } from 'vitest'
import {
  loadSiteForPlatform,
  loadSystemInfoForPlatform,
} from '../src/bootstrapData.js'
import { TAURI_CAPABILITIES, WEB_CAPABILITIES } from '../src/platform/index.js'

describe('Web-only startup data', () => {
  it('never requests /api/site or /api/system/info through the Tauri bridge', async () => {
    const loadSite = vi.fn()
    const loadSystemInfo = vi.fn()
    const tauri = { capabilities: TAURI_CAPABILITIES }

    await expect(loadSiteForPlatform(tauri, loadSite)).resolves.toBeNull()
    await expect(loadSystemInfoForPlatform(tauri, loadSystemInfo)).resolves.toBeNull()
    expect(loadSite).not.toHaveBeenCalled()
    expect(loadSystemInfo).not.toHaveBeenCalled()
  })

  it('keeps both startup reads in the Web build', async () => {
    const loadSite = vi.fn().mockResolvedValue({ loaded: true })
    const loadSystemInfo = vi.fn().mockResolvedValue({ version: '1.2.3' })
    const web = { capabilities: WEB_CAPABILITIES }

    await expect(loadSiteForPlatform(web, loadSite)).resolves.toEqual({ loaded: true })
    await expect(loadSystemInfoForPlatform(web, loadSystemInfo)).resolves.toEqual({
      version: '1.2.3',
    })
  })
})
