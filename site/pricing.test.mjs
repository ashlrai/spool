import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { mkdtempSync, readFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'
import { html, load, markdown } from './pricing.mjs'

const root = fileURLToPath(new URL('..', import.meta.url))
const config = load(root)

test('the pricing page lists every plan id from site/pricing.json', () => {
  const out = mkdtempSync(join(tmpdir(), 'spool-pricing-'))
  try {
    execFileSync('node', [join(root, 'site/build.mjs'), out])
    const page = readFileSync(join(out, 'pricing.html'), 'utf8')
    const text = readFileSync(join(out, 'pricing.md'), 'utf8')
    for (const plan of config.plans) {
      assert.match(page, new RegExp(`data-plan="${plan.id}"`))
      assert.match(page, new RegExp(plan.name))
      assert.match(text, /Spool Cloud pricing/)
    }
    assert.match(page, /Bring your own compute is not billed/)
    assert.match(page, /Outcome charging is off/)
    assert.match(page, /a month/)
    assert.match(page, /a year/)
    assert.doesNotMatch(page, /price_[A-Za-z0-9]/)
    assert.doesNotMatch(html(config), /price_[A-Za-z0-9]/)
    assert.doesNotMatch(markdown(config), /price_[A-Za-z0-9]/)
    assert.match(page, /STRIPE_PRICE_PRO_MONTHLY/)
    const payg = config.plans.find(plan => plan.id === 'payg')
    assert.equal(payg.checkout, false)
  } finally {
    rmSync(out, { recursive: true, force: true })
  }
})
