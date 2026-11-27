import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import test from 'node:test'
import { fileURLToPath } from 'node:url'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')

test('Tauri capability surface is empty', () => {
  const file = path.join(root, 'src-tauri', 'capabilities', 'default.json')
  const capabilities = JSON.parse(fs.readFileSync(file, 'utf8'))
  assert.deepEqual(capabilities.permissions, [])
})

test('Tauri CSP has no generic network or script source', () => {
  const file = path.join(root, 'src-tauri', 'tauri.conf.json')
  const config = JSON.parse(fs.readFileSync(file, 'utf8'))
  const csp = config.app.security.csp
  assert.match(csp, /default-src 'self'/)
  assert.match(csp, /connect-src ipc: http:\/\/ipc\.localhost/)
  assert.doesNotMatch(csp, /unsafe-eval|https:|\s\*\s?/)
})

test('Tauri artwork CSP allows only the fixed custom-protocol image origin', () => {
  const file = path.join(root, 'src-tauri', 'tauri.conf.json')
  const config = JSON.parse(fs.readFileSync(file, 'utf8'))
  const policies = {
    csp: config.app.security.csp,
    devCsp: config.app.security.devCsp,
  }

  for (const [name, policy] of Object.entries(policies)) {
    const directives = new Map(
      policy.split(';').map((raw) => {
        const [directive, ...sources] = raw.trim().split(/\s+/)
        return [directive, sources]
      }),
    )

    assert.deepEqual(directives.get('img-src'), [
      "'self'",
      'data:',
      'http://doriya-artwork.localhost',
    ], name)
    assert.doesNotMatch(policy, /(^|[\s;])\*($|[\s;])/, name)

    for (const [directive, sources] of directives) {
      assert.equal(sources.includes('*'), false, `${name} ${directive}`)
      if (directive !== 'img-src') {
        assert.equal(
          sources.includes('http://doriya-artwork.localhost'),
          false,
          `${name} ${directive}`,
        )
      }
    }
  }

  const production = new Map(
    policies.csp.split(';').map((raw) => {
      const [directive, ...sources] = raw.trim().split(/\s+/)
      return [directive, sources]
    }),
  )
  assert.deepEqual(production.get('connect-src'), ['ipc:', 'http://ipc.localhost'])
})

test('command layer contains no generic URL or header proxy', () => {
  const file = path.join(root, 'src-tauri', 'src', 'commands.rs')
  const source = fs.readFileSync(file, 'utf8')
  for (const forbidden of ['request(', 'open_url(', 'get_token(', 'raw_fetch(']) {
    assert.equal(source.includes(forbidden), false, forbidden)
  }
})
