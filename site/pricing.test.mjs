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
    const inquiry = '/contact?topic=spool-cloud'
    assert.ok(page.includes(`<a href="${inquiry}">Ask about the private beta</a>`))
    assert.ok(text.includes('[Compare plans and usage rates](https://spoolsf.com/pricing)'))
    assert.ok(text.includes('Accept: text/html'))
    for (const guide of [text, markdown(config)]) {
      assert.ok(guide.includes(`[Ask about the private beta](https://spoolsf.com${inquiry})`))
    }
    for (const guide of [page, text, markdown(config)]) {
      assert.match(guide, /needs no account/)
      assert.match(guide, /Signing in alone does not start a hosted factory/)
      assert.match(guide, /an agent run even on your own computer/)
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

test('a plan with seats says what counts for each of them and with how many it begins', () => {
  const shown = markdown(config).split('\n## ')
  const team = config.plans.find(plan => plan.id === 'team')
  const about = shown.find(part => part.startsWith(team.name + '\n'))
  assert.ok(about.includes(`It begins with ${team.min_seats} seats, so with $${team.min_seats * team.monthly_usd} a month.`), about)
  assert.ok(about.includes(`Included each month for each seat: ${team.included.hosted_factory_hours} hosted factory hours, ${team.included.agent_runs} agent runs, ${team.included.compute_minutes} compute minutes.`), about)
  // What a contract sets is not the same as nothing.
  const enterprise = shown.find(part => part.startsWith('Enterprise\n'))
  assert.match(enterprise, /Included each month: what your contract says\./)
  assert.doesNotMatch(markdown(config), /Included each month[^.]*: none/)
  assert.match(html(config), /<p>Included each month for each seat: /)
  // One seat needs no word about seats.
  assert.match(shown.find(part => part.startsWith('Pro\n')), /Included each month: [^.]*\. Hosted/)
})
