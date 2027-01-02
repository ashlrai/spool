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

    const main = page.split('<main id="content"')[1].split('</main>')[0]
    const paths = [...main.matchAll(/href="([^"]+)"/g)].map(match => match[1])
    assert.deepEqual(paths.filter(path => !path.startsWith('#')), ['/#get', inquiry, '/contact'])
    for (const path of ['#cloud-plans', '#rates']) {
      assert.ok(paths.includes(path))
      assert.ok(main.includes(`id="${path.slice(1)}"`))
    }
    assert.match(readFileSync(join(out, 'index.html'), 'utf8'), /id="get"/)
    assert.match(readFileSync(join(out, 'contact.html'), 'utf8'), /id="enterprise-form"/)
    for (const file of ['index.html', 'contact.html', 'pricing.html', 'docs.html', 'agents.html', 'account.html']) {
      const more = readFileSync(join(out, file), 'utf8').match(/<nav aria-label="More">([\s\S]*?)<\/nav>/)
      assert.ok(more, `${file} has the shared navigation`)
      assert.deepEqual([...more[1].matchAll(/<a href="\/pricing">([^<]+)<\/a>/g)].map(link => link[1]), ['Pricing'], `${file} links to pricing once in shared navigation`)
    }
    const agentPage = readFileSync(join(out, 'agents.html'), 'utf8')
    const agentText = readFileSync(join(out, 'agents.md'), 'utf8')
    const setupText = readFileSync(join(out, 'llms.txt'), 'utf8')
    const betaAccess = 'https://spoolsf.com' + inquiry
    for (const guide of [agentPage, agentText, setupText]) {
      assert.match(guide, /Spool Cloud is a paid private beta\./)
      assert.match(guide, /Public signup is closed\./)
      assert.ok(guide.includes(betaAccess))
    }
    assert.ok(agentPage.includes(`<a href="${betaAccess}">Request beta access</a>`))
    assert.match(agentText, /needs a hosted service that anyone can sign up for today/)
    assert.match(setupText, /The local setup\s+below does not activate a hosted factory\./)
    assert.doesNotMatch(main, /<form|<script|\/api\/|checkout/i)
    assert.ok(page.includes('rel="canonical" href="https://spoolsf.com/pricing"'))
    // The build publishes site/pricing.md below its directory link. Refresh it with
    // node --input-type=module -e "import {load,markdown} from './site/pricing.mjs'; process.stdout.write(markdown(load('.')))" > site/pricing.md
    assert.equal(text.slice(text.indexOf('# Spool Cloud pricing')), markdown(config))
    for (const guide of [main, text]) {
      assert.match(guide, /open source/i)
      assert.match(guide, /always-on/i)
      assert.match(guide, /public signup is closed/i)
      assert.match(guide, /GovCon/)
      assert.match(guide, /forward-deployed engineers/i)
      assert.match(guide, /higher limits/)
      assert.match(guide, /infrastructure support/)
    }
  } finally {
    rmSync(out, { recursive: true, force: true })
  }
})

test('the comparison follows the catalog, including the minimum Team bill and shared repos', () => {
  const changed = structuredClone(config)
  const pro = changed.plans.find(plan => plan.id === 'pro')
  const team = changed.plans.find(plan => plan.id === 'team')
  Object.assign(pro, { monthly_usd: 31, annual_usd: 310 })
  Object.assign(team, { monthly_usd: 41, annual_usd: 410, min_seats: 3 })
  Object.assign(team.included, { agent_runs: 475, linked_repos: 21 })
  changed.payg_usd.compute_minute = 0.014
  changed.overage_usd.compute_minute = 0.011
  const visible = html(changed).split('<details')[0]
  const comparison = name => visible.split('</article>').find(article => article.includes(`>${name}<`))
    .replace(/<[^>]+>/g, ' ').replace(/\s+/g, ' ')
  assert.match(comparison('Pay as you go'), /Metered.*\$0 base \+ usage.*\$0\.014 per compute minute/)
  assert.match(comparison('Pro'), /\$31 a month.*\$310 a year/)
  assert.match(comparison('Team'), /\$41 a seat a month.*\$410 a seat a year.*3 seats.*\$123 a month or \$1230 a year/)
  assert.match(comparison('Team'), /per seat.*475 agent runs.*21 linked repos for the team/)
  assert.ok(visible.includes('<th scope="row">Compute minute</th><td>$0.014</td><td>$0.011</td>'))
  assert.doesNotMatch(visible, /STRIPE_PRICE/)
})

test('a plan with seats says what counts for each of them and with how many it begins', () => {
  const shown = markdown(config).split('\n## ')
  const team = config.plans.find(plan => plan.id === 'team')
  const about = shown.find(part => part.startsWith(team.name + '\n'))
  assert.ok(about.includes(`It begins with ${team.min_seats} seats, so with $${team.min_seats * team.monthly_usd} a month or $${team.min_seats * team.annual_usd} a year.`), about)
  assert.ok(about.includes(`Included each month for each seat: ${team.included.hosted_factory_hours} hosted factory hours, ${team.included.agent_runs} agent runs, ${team.included.compute_minutes} compute minutes.`), about)
  // What a contract sets is not the same as nothing.
  const enterprise = shown.find(part => part.startsWith('Enterprise\n'))
  assert.match(enterprise, /Included each month: what your contract says\./)
  assert.doesNotMatch(markdown(config), /Included each month[^.]*: none/)
  assert.match(html(config), /<p>Included each month for each seat: /)
  // One seat needs no word about seats.
  assert.match(shown.find(part => part.startsWith('Pro\n')), /Included each month: [^.]*\. Hosted/)
})
