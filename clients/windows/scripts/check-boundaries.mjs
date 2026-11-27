import fs from 'node:fs'
import path from 'node:path'
import process from 'node:process'
import { fileURLToPath, pathToFileURL } from 'node:url'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
const repo = path.resolve(root, '..', '..')

function fail(message) {
  console.error(`boundary check failed: ${message}`)
  process.exitCode = 1
}

const config = JSON.parse(
  fs.readFileSync(path.join(root, 'src-tauri', 'tauri.conf.json'), 'utf8'),
)
const capabilities = JSON.parse(
  fs.readFileSync(path.join(root, 'src-tauri', 'capabilities', 'default.json'), 'utf8'),
)
const cargo = fs.readFileSync(path.join(root, 'src-tauri', 'Cargo.toml'), 'utf8')
const commands = fs.readFileSync(
  path.join(root, 'src-tauri', 'src', 'commands.rs'),
  'utf8',
)
const platformContract = await import(
  pathToFileURL(path.join(repo, 'webui', 'src', 'platform', 'contract.js')).href
)

if (config.build?.frontendDist !== '../dist') fail('frontendDist must be ../dist')
// W4 起允许打包，但只允许 per-user 的 NSIS 安装包（不产出 MSI / 机器级安装）。
if (config.bundle?.active !== true) fail('W4 must enable installer bundling')
if (JSON.stringify(config.bundle?.targets) !== JSON.stringify(['nsis'])) {
  fail('bundle.targets must be exactly ["nsis"]')
}
if (config.bundle?.windows?.nsis?.installMode !== 'currentUser') {
  fail('NSIS installMode must be currentUser')
}

const csp = config.app?.security?.csp || ''
if (!csp.includes("default-src 'self'")) fail('CSP must default to self')
if (!csp.includes("script-src 'self'")) fail('CSP must not allow remote scripts')
if (csp.includes('unsafe-eval') || csp.includes(' *') || csp.includes('https:')) {
  fail('CSP contains an unsafe script or network source')
}
if (!csp.includes('connect-src ipc: http://ipc.localhost')) {
  fail('CSP must limit connect-src to Tauri IPC')
}

if (!Array.isArray(capabilities.permissions) || capabilities.permissions.length !== 0) {
  fail('capabilities/default.json must expose zero permissions')
}

for (const forbidden of [
  'tauri-plugin-http',
  'tauri-plugin-shell',
  'tauri-plugin-fs',
  'tauri-plugin-process',
]) {
  if (cargo.includes(forbidden)) fail(`forbidden generic plugin dependency: ${forbidden}`)
}
for (const forbidden of ['request', 'open_url', 'get_token', 'raw_fetch']) {
  if (new RegExp(`\\b${forbidden}\\s*\\(`).test(commands)) {
    fail(`generic IPC command appears in commands.rs: ${forbidden}`)
  }
}

if (platformContract.resolveBuildLayout('web').outDir !== '../internal/web/dist') {
  fail('Web build output changed')
}
if (platformContract.resolveBuildLayout('tauri').outDir !== '../clients/windows/dist') {
  fail('Tauri build output is not isolated')
}

if (!process.exitCode) {
  console.log('Windows shell boundaries: OK')
}
