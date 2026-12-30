import { expect, test } from '@playwright/test'
import { execFile } from 'node:child_process'
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs'
import { createServer, type Server } from 'node:http'
import type { AddressInfo } from 'node:net'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

const script = fileURLToPath(new URL('../scripts/page-element.mjs', import.meta.url))
const page = `<!doctype html><title>Form</title>
<style>.save-button{color:rgb(1, 2, 3);padding:4px 8px}</style>
<script>document.cookie='session=planted-cookie';localStorage.setItem('k','planted-storage');window.k='planted-script'</script>
<form id="settings" data-token="planted-data">
  <label>Name <input name="who" value="planted-value"></label>
  <textarea>planted-area</textarea>
  <button class="save-button primary" type="button"><!-- planted-comment -->Save changes<script>'planted-inner'</script></button>
  <a class="help" href="/help?key=planted-query">Help</a>
</form>
<p class="twice">one</p><p class="twice">two</p>`

let server: Server, address: string, root: string

test.beforeAll(async () => {
  server = createServer((request, response) => {
    if (request.url === '/away') response.writeHead(302, {location: 'http://example.invalid/'}).end()
    else response.writeHead(200, {'content-type': 'text/html'}).end(page)
  })
  await new Promise<void>(done => server.listen(0, '127.0.0.1', done))
  address = `http://127.0.0.1:${(server.address() as AddressInfo).port}/`
  root = mkdtempSync(join(tmpdir(), 'spool-element-'))
  mkdirSync(join(root, 'src'))
  mkdirSync(join(root, 'node_modules'))
  writeFileSync(join(root, 'src', 'form.css'), '.save-button { color: red }\n')
  writeFileSync(join(root, 'src', 'other.css'), '.save-button-wide {}\n')
  writeFileSync(join(root, 'node_modules', 'copy.css'), '.save-button {}\n')
})

test.afterAll(() => {
  server.close()
  rmSync(root, {recursive: true, force: true})
})

const run = (...args: string[]) => new Promise<{code: number, out: string, error: string}>(done => {
  execFile(process.execPath, [script, ...args], (failed, out, error) => done({code: failed ? Number(failed.code) : 0, out, error}))
})

test('a named element is told with its selector, looks, note and likely file', async () => {
  const files = () => readdirSync(root, {recursive: true}).map(String).sort()
  const before = files()
  const {code, out, error} = await run(`${address}?token=planted-address`, '--selector', '.save-button', '--note', 'Make it green', '--search', root)
  expect(code, error).toBe(0)
  const found = JSON.parse(out)
  expect(found.selector).toBe('button')
  expect([found.tag, found.role, found.name]).toEqual(['button', 'button', 'Save changes'])
  expect(found.styles).toMatchObject({color: 'rgb(1, 2, 3)', padding: '4px 8px'})
  expect(found.html).toBe('<button class="save-button primary" type="button">Save changes</button>')
  expect(found.files).toEqual([{file: 'src/form.css', matches: ['class save-button']}])
  expect(found.note).toContain('Element: button (button "Save changes")\nChange: Make it green')
  expect(found.cut).toEqual([])
  expect(out).not.toContain('planted')
  expect(files()).toEqual(before)
  expect(readFileSync(join(root, 'src', 'form.css'), 'utf8')).toBe('.save-button { color: red }\n')
})

test('a whole form gives away nothing typed, stored or scripted, and long output says it was cut', async () => {
  const {code, out, error} = await run(address, '--selector', 'body', '--note', 'ü'.repeat(3000))
  expect(code, error).toBe(0)
  const found = JSON.parse(out)
  expect(found.html).toContain('href="/help"')
  expect(out).not.toContain('planted')
  expect(found.cut).toContain('note')
  expect(Buffer.byteLength(found.note)).toBeLessThanOrEqual(2000)
})

test('other computers, redirects to them and unclear selectors are refused', async () => {
  for (const [url, selector, says] of [
    ['http://example.com/', 'body', 'only pages on this computer'],
    ['http://127.0.0.1.example.com/', 'body', 'only pages on this computer'],
    ['file:///etc/hosts', 'body', 'only pages on this computer'],
    [`${address}away`, 'body', 'page-element: '],
    [address, '.twice', '2 elements have this selector'],
    [address, '.missing', 'no element has this selector'],
  ]) {
    const {code, out, error} = await run(url, '--selector', selector, '--note', 'x')
    expect([code, out], url).toEqual([2, ''])
    expect(error).toContain(says)
  }
})

test('a click picks one element and does nothing else', async ({page: view}) => {
  await view.setContent(`<button onclick="document.title='pressed'">Press</button>`)
  // Loaded by its path, as the type check sees `tests` without `scripts`.
  const {pick} = await import(pathToFileURL(script).href)
  const chosen = pick(view)
  await view.locator('html[data-spool-picking]').waitFor()
  await view.getByRole('button').click()
  await expect(await chosen).toHaveText('Press')
  expect(await view.title()).toBe('')
})
