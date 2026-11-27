import { readFileSync } from 'node:fs'
import { compileTemplate, parse } from 'vue/compiler-sfc'
import { describe, expect, it } from 'vitest'

function readView(name) {
  return readFileSync(new URL(`../src/views/${name}.vue`, import.meta.url), 'utf8')
}

/**
 * Compile the SFC template to a Vue AST. This catches "the source text no
 * longer says X" regressions without requiring a DOM test environment, which
 * this package intentionally does not ship.
 */
function templateAst(name) {
  const filename = `src/views/${name}.vue`
  const source = readView(name)
  const { descriptor, errors } = parse(source, { filename })
  expect(errors).toEqual([])
  expect(descriptor.template).not.toBeNull()
  const compiled = compileTemplate({
    source: descriptor.template.content,
    filename,
    id: `w1-${name.toLowerCase()}`,
    compilerOptions: { prefixIdentifiers: false },
  })
  expect(compiled.errors).toEqual([])
  // The compiled AST folds v-if into branch nodes. The parser AST keeps the
  // source-level directive, which is what these contract assertions inspect.
  expect(descriptor.template.ast).toBeTruthy()
  return descriptor.template.ast
}

function walk(node, visit) {
  visit(node)
  for (const child of node.children || []) walk(child, visit)
  for (const branch of node.branches || []) walk(branch, visit)
}

function elements(ast) {
  const out = []
  walk(ast, (node) => {
    if (node.type === 1) out.push(node)
  })
  return out
}

function attr(node, name) {
  // compiler-sfc stores directive names without the leading `v-`.
  const normalized = name.startsWith('v-') ? name.slice(2) : name
  const [directive, argument] = normalized.split(':')
  const prop = (node.props || []).find((candidate) => candidate.name === directive
    && (argument == null || candidate.arg?.content === argument))
  if (!prop) return null
  if (prop.type === 6) return prop.value?.content ?? ''
  if (prop.type === 7) return { expression: prop.exp?.content ?? '', rawName: prop.rawName }
  return null
}

function descendantText(node) {
  let text = ''
  walk(node, (child) => {
    if (child.type === 2) text += child.content
    if (child.type === 5) text += child.content?.content || ''
    if (child.type === 1 && child.tag === 'AppIcon') text += ` [icon:${attr(child, 'name')}] `
  })
  return text.replace(/\s+/g, ' ').trim()
}

function hrefs(ast) {
  return elements(ast)
    .filter((node) => node.tag === 'router-link')
    .map((node) => attr(node, 'to'))
    .filter((value) => typeof value === 'string')
}

describe('W1 native browsing surfaces', () => {
  it('does not render v1 library paths that the DTO never supplies', () => {
    const home = readView('Home')
    expect(home).toContain('function libSummary(lib)')
    expect(home).not.toContain('全部目录')
    expect(home).not.toMatch(/libSummary\([^)]*\)[^\n]*lib\.path/)

    const library = readView('Library')
    expect(library).toContain('v-if="!nativeShell && typeof lib?.path === \'string\' && lib.path"')

    const detail = readView('Detail')
    expect(detail).toContain('function fileLocation(f)')
    expect(detail).toContain('return !nativeShell && typeof f?.path === \'string\' ? f.path : \'\'')
  })

  it('keeps continue watching visible as read-only content when no player is available', () => {
    const ast = templateAst('Home')
    const nodes = elements(ast)
    const section = nodes.find((node) => node.tag === 'section' && descendantText(node).includes('继续观看'))

    expect(section).toBeTruthy()
    expect(attr(section, 'v-if')).toMatchObject({ expression: 'continueList.length' })

    const readonly = nodes.filter((node) => attr(node, 'class') === 'wide-card continue-readonly')
    expect(readonly).toHaveLength(1)
    expect(attr(readonly[0], 'v-for')).toMatchObject({ expression: '(c, i) in continueList' })
    expect(attr(readonly[0], 'bind:aria-label') || attr(readonly[0], ':aria-label')).toMatchObject({
      expression: '`${c.item.name}，当前客户端不可播放`',
    })
    expect(descendantText(readonly[0])).toContain('不可播放')
    expect(hrefs(ast)).not.toContain('/play/${c.file_id}')
  })

  it('hides settings and browse CTAs from the native empty and library states', () => {
    const home = templateAst('Home')
    const homeHrefs = hrefs(home)
    expect(homeHrefs).not.toContain('/play/')
    expect(homeHrefs).toContain('/settings')
    expect(homeHrefs).toContain('/browse')

    const cta = elements(home).find((node) => attr(node, 'class') === 'row-flex wrap')
    expect(attr(cta, 'v-if')).toMatchObject({ expression: '!nativeShell' })

    const library = templateAst('Library')
    const scan = elements(library)
      .filter((node) => node.tag === 'router-link' && attr(node, 'to') === '/settings')
    expect(scan).toHaveLength(1)
    expect(attr(scan[0], 'v-if')).toMatchObject({ expression: 'canScan' })
    expect(readView('Library')).toContain('const canScan = platform.capabilities.adminSettings === true')
  })

  it('keeps legacy W1 copy intact while exposing capability-gated play actions', () => {
    const detail = templateAst('Detail')
    const actions = elements(detail).filter((node) => attr(node, 'class') === 'btn play block mt-4')
    expect(actions).toHaveLength(1)
    expect(attr(actions[0], 'v-if')).toMatchObject({ expression: 'canPlay || !nativeShell' })
    expect(readView('Detail')).toContain('Windows 原生播放将在 W2 接入')

    const season = templateAst('Season')
    const playButtons = elements(season)
      .filter((node) => node.tag === 'button' && attr(node, 'class') === 'btn play sm')
    expect(playButtons).toHaveLength(1)
    expect(attr(playButtons[0], 'v-if')).toMatchObject({ expression: 'canPlay' })
    expect(readView('Season')).toContain('当前客户端不可播放')
  })
})
