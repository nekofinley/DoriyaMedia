import { afterEach, describe, expect, it, vi } from 'vitest'
import { artworkServerNamespace, createPlatform, TAURI_COMMANDS } from '../src/platform/index.js'

const ARTWORK_ORIGIN = 'http://doriya-artwork.localhost'
const NAMESPACE_PATTERN = /^[0-9a-f]{16}$/
const MEDIA_SERVER = 'https://media.example'
const OTHER_SERVER = 'https://other.example'

function bootState(serverBaseUrl) {
  return {
    server: serverBaseUrl ? { baseUrl: serverBaseUrl } : null,
    session: { state: 'signed_out' },
  }
}

afterEach(() => {
  vi.unstubAllEnvs()
  vi.resetModules()
})

describe('artwork URL adapters', () => {
  it('uses a stable 16-character lowercase hex namespace for a server', async () => {
    await expect(artworkServerNamespace(MEDIA_SERVER)).resolves.toMatch(NAMESPACE_PATTERN)
    await expect(artworkServerNamespace(MEDIA_SERVER))
      .resolves.toBe(await artworkServerNamespace(MEDIA_SERVER))
    await expect(artworkServerNamespace(OTHER_SERVER))
      .resolves.not.toBe(await artworkServerNamespace(MEDIA_SERVER))
    await expect(artworkServerNamespace(MEDIA_SERVER)).resolves.toBe('36817ef6ccdba881')
  })

  it('uses the fixed Tauri protocol and server namespace after bootstrap', async () => {
    const invoke = vi.fn().mockResolvedValue(bootState(MEDIA_SERVER))
    const tauri = createPlatform('tauri', { invoke })
    const namespace = await artworkServerNamespace(MEDIA_SERVER)

    await tauri.init()

    expect(invoke).toHaveBeenCalledWith(TAURI_COMMANDS.BOOTSTRAP, {})
    expect(tauri.artworkUrl(42, 'poster'))
      .toBe(`${ARTWORK_ORIGIN}/${namespace}/42/poster`)
    expect(tauri.artworkUrl(42, 'backdrop'))
      .toBe(`${ARTWORK_ORIGIN}/${namespace}/42/backdrop`)
    expect(tauri.artworkUrl(42, 'still'))
      .toBe(`${ARTWORK_ORIGIN}/${namespace}/42/still`)
  })

  it('does not generate an artwork request before the server is known', async () => {
    const tauri = createPlatform('tauri')
    expect(tauri.artworkUrl(42, 'poster')).toBe('')

    const invoke = vi.fn().mockResolvedValue(bootState(null))
    const unbound = createPlatform('tauri', { invoke })
    await unbound.init()
    expect(unbound.artworkUrl(42, 'poster')).toBe('')
  })

  it('changes the URL when switching servers and clears it before the switch lands', async () => {
    const invoke = vi.fn()
      .mockResolvedValueOnce(bootState(MEDIA_SERVER))
      .mockResolvedValueOnce(bootState(OTHER_SERVER))
      .mockImplementationOnce(async () => {
        expect(tauriPlatform.artworkUrl(42, 'poster')).toBe('')
        return bootState(MEDIA_SERVER)
      })
    const tauriPlatform = createPlatform('tauri', { invoke })

    await tauriPlatform.init()
    const first = tauriPlatform.artworkUrl(42, 'poster')
    expect(first).toContain(`/${await artworkServerNamespace(MEDIA_SERVER)}/42/poster`)

    await tauriPlatform.system.setServer(OTHER_SERVER)
    const second = tauriPlatform.artworkUrl(42, 'poster')
    expect(second).toContain(`/${await artworkServerNamespace(OTHER_SERVER)}/42/poster`)
    expect(second).not.toBe(first)

    await tauriPlatform.system.setServer(MEDIA_SERVER)
    expect(tauriPlatform.artworkUrl(42, 'poster')).toBe(first)
  })

  it('does not let an older session response overwrite the active server namespace', async () => {
    let resolveOldSession
    const invoke = vi.fn().mockImplementation((command) => {
      if (command === TAURI_COMMANDS.BOOTSTRAP) {
        return Promise.resolve(bootState(MEDIA_SERVER))
      }
      if (command === TAURI_COMMANDS.SESSION) {
        return new Promise((resolve) => {
          resolveOldSession = resolve
        })
      }
      if (command === TAURI_COMMANDS.SET_SERVER) {
        return Promise.resolve(bootState(OTHER_SERVER))
      }
      return Promise.reject(new Error(`unexpected command: ${command}`))
    })
    const tauriPlatform = createPlatform('tauri', { invoke })

    await tauriPlatform.init()
    const staleSession = tauriPlatform.system.session()
    await tauriPlatform.system.setServer(OTHER_SERVER)
    resolveOldSession({ state: 'authenticated', user: { id: 1, name: 'old' } })
    await staleSession

    expect(tauriPlatform.artworkUrl(42, 'poster'))
      .toContain(`/${await artworkServerNamespace(OTHER_SERVER)}/42/poster`)
  })

  it('keeps the legacy web artwork path behind the same validated interface', () => {
    const web = createPlatform('web')

    expect(web.artworkUrl(42, 'poster')).toBe('/api/img/42/poster')
    expect(web.artworkUrl(42, 'backdrop')).toBe('/api/img/42/backdrop')
    expect(web.artworkUrl(42, 'still')).toBe('/api/img/42/still')
  })

  it.each([0, -1, 1.5, NaN, Infinity, Number.MAX_SAFE_INTEGER + 1, '42', '1/2', null, undefined, true])(
    'rejects invalid artwork item ID %s on both platforms',
    (itemId) => {
      for (const kind of ['web', 'tauri']) {
        expect(() => createPlatform(kind).artworkUrl(itemId, 'poster')).toThrow(TypeError)
      }
    },
  )

  it.each(['', 'Poster', 'poster ', 'poster/backdrop', 'poster?size=large', 'poster#fragment', '../poster', null, undefined])(
    'rejects invalid artwork kind %s on both platforms',
    (kind) => {
      for (const platformKind of ['web', 'tauri']) {
        expect(() => createPlatform(platformKind).artworkUrl(42, kind)).toThrow(TypeError)
      }
    },
  )

  it('delegates imgUrl to the active platform while preserving art helpers', async () => {
    vi.stubEnv('VITE_APP_PLATFORM', 'web')
    vi.resetModules()
    const { artIf, artUrl, imgUrl } = await import('../src/api.js')
    const item = {
      id: 101,
      poster_path: 'poster.jpg',
      backdrop_path: 'backdrop.jpg',
      still_path: 'still.jpg',
    }

    expect(imgUrl(101, 'poster')).toBe('/api/img/101/poster')
    expect(artUrl(item)).toBe('/api/img/101/still')
    expect(artUrl({ ...item, still_path: null })).toBe('/api/img/101/backdrop')
    expect(artUrl({ ...item, still_path: null, backdrop_path: null })).toBe('/api/img/101/poster')
    expect(artIf(item, 'backdrop')).toBe('/api/img/101/backdrop')
    expect(artIf({ id: 101 }, 'poster')).toBe('')
    expect(() => imgUrl(0, 'poster')).toThrow(TypeError)
  })

  it('delegates imgUrl to the Tauri artwork protocol', async () => {
    vi.stubEnv('VITE_APP_PLATFORM', 'tauri')
    vi.resetModules()
    const [{ imgUrl }, { createPlatform: createTauri }] = await Promise.all([
      import('../src/api.js'),
      import('../src/platform/index.js'),
    ])

    // The application singleton starts without a server; the API helper must
    // fail closed rather than minting a cacheable URL.
    expect(imgUrl(42, 'still')).toBe('')

    const singleton = createTauri('tauri')
    expect(singleton.artworkUrl(42, 'still')).toBe('')
  })
})
