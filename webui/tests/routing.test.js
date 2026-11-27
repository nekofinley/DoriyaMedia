import { readFileSync } from 'node:fs'
import { describe, expect, it, vi } from 'vitest'
import { createRoutes } from '../src/routes.js'
import { createAccessGuard } from '../src/routerGuard.js'
import { TAURI_CAPABILITIES, WEB_CAPABILITIES } from '../src/platform/index.js'

function routeByPath(routes, path) {
  return routes.find((route) => route.path === path)
}

describe('route capability policy', () => {
  it('marks the Web player and Web-only management routes fail-closed', () => {
    const routes = createRoutes(() => {})

    expect(routeByPath(routes, '/play/:fileId').meta.requiredCapability)
      .toEqual(['webPlayer', 'nativePlayer'])
    expect(routeByPath(routes, '/settings').meta.requiredCapability).toBe('adminSettings')
    expect(routeByPath(routes, '/requests/manage').meta.requiredCapability).toBe('adminSettings')
    expect(routeByPath(routes, '/browse/:id?').meta.requiredCapability).toBe('webFeatures')
  })

  it.each([
    ['/settings', { path: '/settings', fullPath: '/settings', meta: { admin: true, requiredCapability: 'adminSettings' } }],
    ['/requests/manage', { path: '/requests/manage', fullPath: '/requests/manage', meta: { admin: true, requiredCapability: 'adminSettings' } }],
  ])('blocks %s in the native shell before auth loading', async (_label, target) => {
    const loadMe = vi.fn()
    const onUnsupported = vi.fn()
    const guard = createAccessGuard({
      loadMe,
      capabilities: TAURI_CAPABILITIES,
      onUnsupported,
    })

    await expect(guard(target)).resolves.toEqual({ path: '/' })
    expect(onUnsupported).toHaveBeenCalledWith(target, target.meta.requiredCapability)
    expect(loadMe).not.toHaveBeenCalled()
  })

  it('keeps the same routes available to the Web platform', async () => {
    const target = {
      path: '/play/7',
      fullPath: '/play/7',
      meta: { requiredCapability: ['webPlayer', 'nativePlayer'] },
    }
    const guard = createAccessGuard({
      loadMe: vi.fn().mockResolvedValue({ id: 1, role: 'user' }),
      capabilities: WEB_CAPABILITIES,
    })

    await expect(guard(target)).resolves.toBe(true)
  })

  it.each([
    ['web', WEB_CAPABILITIES],
    ['native', TAURI_CAPABILITIES],
  ])('treats player capabilities as an OR gate on %s', async (_label, capabilities) => {
    const target = {
      path: '/play/7',
      fullPath: '/play/7',
      meta: { requiredCapability: ['webPlayer', 'nativePlayer'] },
    }
    const loadMe = vi.fn().mockResolvedValue({ id: 1, role: 'user' })
    const guard = createAccessGuard({ loadMe, capabilities })

    await expect(guard(target)).resolves.toBe(true)
    expect(loadMe).toHaveBeenCalledTimes(1)
  })

  it('rejects the player route when neither engine is available', async () => {
    const target = {
      path: '/play/7',
      fullPath: '/play/7',
      meta: { requiredCapability: ['webPlayer', 'nativePlayer'] },
    }
    const loadMe = vi.fn()
    const onUnsupported = vi.fn()
    const guard = createAccessGuard({
      loadMe,
      capabilities: { ...WEB_CAPABILITIES, webPlayer: false, nativePlayer: false },
      onUnsupported,
    })

    await expect(guard(target)).resolves.toEqual({ path: '/' })
    expect(onUnsupported).toHaveBeenCalledWith(target, 'webPlayer')
    expect(loadMe).not.toHaveBeenCalled()
  })

  it('fails closed when a client exposes only web capabilities on the player route', async () => {
    const target = {
      path: '/play/7',
      fullPath: '/play/7',
      meta: { requiredCapability: ['webPlayer', 'nativePlayer'] },
    }
    const guard = createAccessGuard({
      loadMe: vi.fn(),
      capabilities: { ...TAURI_CAPABILITIES, nativePlayer: false },
    })

    await expect(guard(target)).resolves.toEqual({ path: '/' })
  })

  it('preserves the requested route when sending an unauthenticated user to login', async () => {
    const target = {
      path: '/item/42',
      fullPath: '/item/42?tab=files',
      meta: {},
    }
    const guard = createAccessGuard({
      loadMe: vi.fn().mockResolvedValue(null),
      capabilities: WEB_CAPABILITIES,
    })

    await expect(guard(target)).resolves.toEqual({
      path: '/login',
      query: { redirect: '/item/42?tab=files' },
    })
  })

  it('keeps a server-confirmed admin out of Web-only settings in the native shell', async () => {
    const target = {
      path: '/settings',
      fullPath: '/settings',
      meta: { admin: true, requiredCapability: 'adminSettings' },
    }
    const loadMe = vi.fn().mockResolvedValue({ id: 1, role: 'admin' })
    const onUnsupported = vi.fn()
    const guard = createAccessGuard({
      loadMe,
      capabilities: TAURI_CAPABILITIES,
      onUnsupported,
    })

    await expect(guard(target)).resolves.toEqual({ path: '/' })
    expect(onUnsupported).toHaveBeenCalledWith(target, 'adminSettings')
    expect(loadMe).not.toHaveBeenCalled()
  })
})

describe('desktop login chunk discovery', () => {
  it('uses static literal login imports that Vite can analyze', () => {
    const source = readFileSync(new URL('../src/router.js', import.meta.url), 'utf8')

    expect(source).toContain("const webLoginComponent = () => import('./views/Login.vue')")
    expect(source).toContain("const desktopLoginComponent = () => import('./views/DesktopLogin.vue')")
    expect(source).not.toMatch(/import\s*\(\s*platform\.kind/)
  })
})

describe('player chunk selection', () => {
  it('keeps both player imports as static literal chunks', () => {
    const source = readFileSync(new URL('../src/routes.js', import.meta.url), 'utf8')

    expect(source).toContain("const webPlayerComponent = () => import('./views/Player.vue')")
    expect(source).toContain("const nativePlayerComponent = () => import('./views/NativePlayer.vue')")
  })
})
