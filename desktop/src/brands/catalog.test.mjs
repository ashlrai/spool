// Run from the checkout with Node 22+
// node --experimental-strip-types --test desktop/src/brands/catalog.test.mjs
import assert from 'node:assert/strict'
import { readFileSync, readdirSync } from 'node:fs'
import test from 'node:test'
import agents from '../../../adapters/agents.json' with { type: 'json' }
import { brandKey, brandTones, identityMark, workerMarks } from './catalog.ts'

const folder = new URL('../../public/brands/', import.meta.url)
const read = file => readFileSync(new URL(file, folder), 'utf8')

test('identity icons prefer the declared provider and only fall back to exact worker keys', () => {
  assert.equal(identityMark('custom', 'codex'), 'codex')
  assert.equal(identityMark('custom', 'local'), 'local')
  assert.equal(identityMark('claude', 'codex'), 'claude')
  assert.equal(identityMark('ollama', 'local'), 'ollama')
  assert.equal(identityMark(null, 'agy'), 'antigravity')
  for (const id of [undefined, 'codex-other', 'personal-qwen', 'swe-2', 'local-review', 'mini-grok']) {
    assert.equal(identityMark('custom', id), null)
  }
})

test('a worker shows the tool it drives and the model inside it', () => {
  const marks = (...args) => Object.values(workerMarks(...args))
  assert.deepEqual(marks('claude', 'claude', 'claude-opus-5-6'), ['claude-code', 'claude'])
  assert.deepEqual(marks('codex', 'codex', 'gpt-6.2'), ['codex', 'openai'])
  assert.deepEqual(marks('agy', 'antigravity', 'gemini-4-neon-high'), ['antigravity', 'gemini'])
  assert.deepEqual(marks('devin-air', 'devin', 'swe-2-1-high'), ['devin', null])
  assert.deepEqual(marks('devin-air', 'devin', 'glm-5.3'), ['devin', 'zai'])
  assert.deepEqual(marks('mine', 'custom', 'unheard-of'), [null, null])
})

test('the name in the app is drawn from the brand file', () => {
  const file = readFileSync(new URL('../../../brand/spool-wordmark.svg', import.meta.url), 'utf8')
  const app = readFileSync(new URL('../Spools.tsx', import.meta.url), 'utf8')
  for (const [, path] of file.matchAll(/ d="(M(?:49|242)[^"]+)"/g)) assert.ok(app.includes(path), path)
})

test('names, workers, models and usage windows share an explicit brand catalog', () => {
  const examples = {
    spool: ['SPOOL', 'Spool Desktop'],
    freefall: ['Freefall', 'Freefall CLI'],
    openai: ['GPT-6.2-sol', 'OpenAI credits', 'openai-grant', 'o4-mini', 'ChatGPT Desktop',
      'Skydive', 'ChatGPT · Skydive'],
    'chatgpt-dot': ['OpenAI Dot', 'ChatGPT dot', 'Dot', 'dots'],
    codex: ['codex-primary', 'codex-secondary', 'mini-codex', 'Codex Dual', 'OpenAI · Codex'],
    anthropic: ['Anthropic', 'Anthropic credits', 'anthropic-grant'],
    claude: ['claude-week', 'studio-claude',
      'Claude Opus 5.6', 'claude-sonnet-5-6', 'claude-fable-5-2', 'fable', 'haiku'],
    'claude-duet': ['duet-day', 'duet-week', 'Duet', 'Claude Duet', 'ClaudeDuet', 'Anthropic Duet'],
    'claude-code': ['Claude Code', 'claude-cli-dual', 'Anthropic Claude Code'],
    gemini: ['gemini-4-neon-low', 'neon-low', 'google-short', 'Google · weekly', 'Google AI Ultra', 'Google Ultra'],
    antigravity: ['AGY', 'Google Antigravity', 'Google AI Ultra · Antigravity'],
    grok: ['grok-week', 'grok-4.7', 'Grok Build', 'xAI Grok', 'GrokBuild Cloud', 'x.ai Grok Build'],
    grokbot: ['Grok Bot', 'xAI GrokBot', 'x.ai Grok Bot'],
    xai: ['x.ai'],
    devin: ['devin-pro-day', 'devin-pro-week', 'devin-max-week', 'Devin CLI', 'Cognition AI Devin',
      'swe-2-1-high', 'studio-swe-2-flash-high'],
    zai: ['Z.ai', 'GLM Lite subscription', 'glm-week', 'glm-5.3-flashx'],
    qwen: ['studio-qwen', 'mlx-community/Qwen3.5-4B', 'peer-1-qwen'],
    lmstudio: ['LM Studio'],
    openrouter: ['OpenRouter', 'Open Router'],
    litellm: ['LiteLLM', 'LiteLLM Proxy'],
    ollama: ['studio-ollama'],
    meta: ['llama3.2:8b'],
    instinct: ['Instinct'],
    muse: ['Muse Code', 'muse-spark-1.3', 'Muse'],
    mcp: ['Model Context Protocol'],
    chrome: ['Google Chrome'],
    'github-copilot': ['GitHub Copilot'],
    minimax: ['MiniMax', 'Mini Max'],
    slack: ['Slack'],
    gmail: ['Google Mail', 'Gmail'],
    'google-calendar': ['Google Calendar', 'google_calendar', 'gcal'],
    'google-drive': ['Google Drive', 'GoogleDrive', 'google_drive', 'gdrive'],
    'google-services': ['Google Contacts', 'Google Docs', 'google_sheets', 'google-slides'],
    microsoft: ['Microsoft Teams', 'outlook-email', 'SharePoint'],
    notion: ['Notion'],
    posthog: ['PostHog', 'Post Hog'],
    figma: ['Figma'],
    cloudflare: ['Cloudflare Docs'],
    vercel: ['Vercel', 'Vercel AI'],
    supabase: ['Supabase'],
    neon: ['Neon'],
    postgres: ['PostgreSQL'],
  }
  for (const [key, ids] of Object.entries(examples)) {
    for (const id of ids) assert.equal(brandKey(id), key, id)
  }
})

test('custom workers, paths and markup never become an asset URL', () => {
  for (const id of [
    '', 'local', 'OpenAI-compatible', 'custom', 'not-claude', 'search', 'constructor',
    'NOCA', 'NVIDIA NOCA', 'iMessage', 'dot-net', 'dotnet',
    '__proto__', 'toString', '<svg>', 'https://example.org/', 'grok/../x', '/qwen',
    'codex"><script>', 'claude-' + 'x'.repeat(256),
  ]) assert.equal(brandKey(id), null, id)
})

test('all declared marks are local, attributed, and contain only static SVG geometry', () => {
  const files = readdirSync(folder).filter(name => name.endsWith('.svg')).sort()
  const notice = read('NOTICE.txt')
  assert.deepEqual(files, Object.keys(brandTones).map(key => key + '.svg').sort())
  assert.match(read('LICENSE-LobeHub.txt'), /Copyright \(c\) 2023 LobeHub/)
  assert.match(read('LICENSE-Freefall.txt'), /Copyright \(c\) 2026 Freefall contributors/)
  assert.equal(read('spool.svg'), read('../spool.svg'))
  const staticTags = new Set([
    'svg', 'title', 'path', 'rect', 'ellipse', 'g', 'defs', 'linearGradient', 'stop',
    'mask', 'filter', 'feBlend', 'feFlood', 'feGaussianBlur',
  ])
  for (const [key, tone] of Object.entries(brandTones)) {
    assert.equal(brandKey(key), key)
    const name = key + '.svg'
    assert.ok(notice.includes(name), name)
    const svg = read(name)
    assert.ok(svg.length < 20_000)
    assert.match(svg, /^<svg [^>]*viewBox="0 0 (?:24 24|64 64|256 [1-5]\d\d|372\.14 371\.53)"/)
    assert.match(svg, /<(?:path|rect) /)
    if (tone === 'mono') {
      const fills = new Set(Array.from(svg.matchAll(/\bfill="([^"]+)"/g), m => m[1]))
      fills.delete('none')
      assert.ok(fills.size <= 1 && !svg.includes('Gradient'), name)
    } else {
      assert.equal(svg.includes('currentColor'), false, name)
    }
    assert.doesNotMatch(svg, /<!|<\?|&|@import|href|<style|\bon\w+\s*=|url\((?!#)|javascript:|data:/i, name)
    for (const match of svg.matchAll(/<\/?([^\s>]+)/g)) assert.ok(staticTags.has(match[1]), name)
    for (const match of svg.matchAll(/\bstyle="([^"]+)"/g)) assert.equal(match[1], 'flex:none;line-height:1')
    for (const match of svg.matchAll(/url\(#([a-zA-Z0-9_-]+)\)/g)) {
      assert.ok(svg.includes('id="' + match[1] + '"'), name)
    }
  }
})

test('every agent that can be connected has a mark, found by its name in the pool', () => {
  for (const agent of agents) {
    assert.ok(agent.mark in brandTones, agent.id)
    if (agent.kind) assert.equal(workerMarks(agent.id).tool, agent.mark, agent.id)
  }
})

test('the phone has the mark of every persistent agent', () => {
  const engine = readFileSync(new URL('../../../src/remote.rs', import.meta.url), 'utf8')
  for (const { mark } of agents.filter(agent => agent.kind === 'persistent')) assert.ok(engine.includes(`"${mark}.svg" => include_bytes`), mark)
})

test('the phone winds its spools in the colors of the app', () => {
  const threads = path => Object.fromEntries(readFileSync(new URL(path, import.meta.url), 'utf8').split('\n').flatMap(line =>
    Array.from(line.matchAll(/\[data-thread=([a-z-]+)\]/g), m => [m[1], line.match(/--thread:([^}]+)/)[1]])))
  const { 'claude-code': _, ...app } = threads('../spools.css')
  assert.deepEqual(threads('../../../src/remote/page/app.css'), app)
})

test('black logos turn white on the phone in the dark', () => {
  const own = path => readFileSync(new URL('../../../src/' + path, import.meta.url), 'utf8')
  const served = Array.from(own('remote.rs').matchAll(/"([a-z-]+)\.svg" => include_bytes/g), m => m[1])
  const turned = own('remote/page/app.css').match(/\.mark:is\(([^)]+)\)\{filter/)[1]
  assert.equal(turned, served.filter(key => brandTones[key] === 'mono').map(key => '.' + key).join(','))
})
