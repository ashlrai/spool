import assert from 'node:assert/strict'
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'
import { html, load, markdown } from './pricing.mjs'

const config = load(fileURLToPath(new URL('..', import.meta.url)))

test('both pages show what extra usage costs, as site/pricing.json has it', () => {
  for (const page of [html(config), markdown(config)]) {
    assert.match(page, /Usage prices/)
    assert.match(page, /Hosted factory hour: \$0\.08 per hour over what a plan includes, \$0\.10 per hour pay as you go\./)
    assert.match(page, /Compute minute: \$0\.01 per minute over what a plan includes, \$0\.012 per minute pay as you go\./)
    assert.ok(page.indexOf('Hosted factory hour:') < page.indexOf('Agent run:'))
    assert.match(page, /Credit packs: \$20, \$50 and \$100\./)
  }
})

test('both pages say which plans have failover', () => {
  const [page, text] = [html(config), markdown(config)]
  for (const [id, name, answer] of [['pro', 'Pro', 'yes'], ['local', 'Local', 'no']]) {
    const article = page.split(`data-plan="${id}"`)[1].split('</article>')[0]
    assert.match(article, new RegExp(`Failover: ${answer}\\.`))
    assert.match(text.split(`## ${name}\n`)[1].split('\n## ')[0], new RegExp(`Failover: ${answer}\\.`))
  }
})

test('a meter name is escaped, and the parts without data are left out', () => {
  const odd = structuredClone(config)
  odd.overage_usd = { '<script>': 1 }
  assert.match(html(odd), /&lt;script&gt;: \$1 over/)
  assert.doesNotMatch(html(odd), /<script>/)
  delete odd.overage_usd
  odd.credit_packs_usd = []
  for (const page of [html(odd), markdown(odd)]) assert.doesNotMatch(page, /Usage prices|Credit packs/)
})
