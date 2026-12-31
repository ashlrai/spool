/* The public pricing page. It reads site/pricing.json and names Stripe env vars, never a price id. */
import { readFileSync } from 'node:fs'
import { join } from 'node:path'

const safe = text => String(text).replace(/[&<>"]/g, sign => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[sign])

export function load(root) {
  return JSON.parse(readFileSync(join(root, 'site/pricing.json'), 'utf8'))
}

function money(amount) {
  if (amount == null) return 'Contact'
  if (amount === 0) return '$0'
  return `$${amount}`
}

/** What a plan has each month, in whole sentences. With seats, the usage counts for each of them. */
function included(plan) {
  const row = plan.included
  if (Object.values(row).every(amount => amount == null)) return 'Included each month: what your contract says.'
  const usage = []
  if (row.hosted_factory_hours) usage.push(`${row.hosted_factory_hours} hosted factory hours`)
  if (row.agent_runs) usage.push(`${row.agent_runs} agent runs`)
  if (row.compute_minutes) usage.push(`${row.compute_minutes} compute minutes`)
  const whole = []
  if (row.linked_repos) whole.push(`${row.linked_repos} linked repos`)
  if (!plan.per_seat && row.seats) whole.push(`${row.seats} seat${row.seats === 1 ? '' : 's'}`)
  if (!plan.per_seat) return `Included each month: ${[...usage, ...whole].join(', ') || 'none'}.`
  return `Included each month for each seat: ${usage.join(', ') || 'none'}.${whole.length ? ` For the whole team: ${whole.join(', ')}.` : ''}`
}

function priceLine(plan) {
  if (plan.monthly_usd == null) return 'Contact'
  const seat = plan.per_seat ? ' a seat' : ''
  const least = plan.per_seat && plan.min_seats > 1
    ? `. It begins with ${plan.min_seats} seats, so with ${money(plan.min_seats * plan.monthly_usd)} a month` : ''
  return `${money(plan.monthly_usd)}${seat} a month, or ${money(plan.annual_usd)}${seat} a year${least}`
}

const yesNo = value => (value ? 'yes' : 'no')

const METER_NAMES = { hosted_factory_hour: 'Hosted factory hour', agent_run: 'Agent run', compute_minute: 'Compute minute' }

// A unit price can have more than two places. Show all of them, and never only one.
function unitMoney(amount) {
  return typeof amount === 'number' && /\.\d$/.test(String(amount)) ? `$${amount}0` : money(amount)
}

function usageLines(config) {
  return Object.entries(config.overage_usd ?? {}).map(([meter, overage]) => {
    const name = Object.hasOwn(METER_NAMES, meter) ? METER_NAMES[meter] : meter
    const unit = config.meters?.[meter]?.unit
    const per = unit ? ` per ${unit}` : ''
    return `${name}: ${unitMoney(overage)}${per} over what a plan includes, ${unitMoney(config.payg_usd?.[meter])}${per} pay as you go.`
  })
}

function creditLine(config) {
  const packs = (config.credit_packs_usd ?? []).map(money)
  if (!packs.length) return ''
  const last = packs.pop()
  return `Credit packs: ${packs.length ? `${packs.join(', ')} and ${last}` : last}.`
}

function envNames(plan) {
  return [plan.stripe_price_monthly_env, plan.stripe_price_annual_env].filter(Boolean)
}

export function html(config) {
  const plans = config.plans.map(plan => {
    const names = envNames(plan)
    const stripe = names.length
      ? `<p>Stripe prices come from ${names.map(safe).join(' and ')}.</p>`
      : '<p>This plan has no Stripe price.</p>'
    return `<article data-plan="${safe(plan.id)}">
<h2>${safe(plan.name)}</h2>
<p>${safe(priceLine(plan))}.</p>
<p>${safe(included(plan))}</p>
<p>Hosted factory: ${yesNo(plan.hosted_factory)}. Failover: ${yesNo(plan.failover)}. Outcome charging: ${plan.billing.outcome ? 'on' : 'off'}.</p>
${stripe}
</article>`
  }).join('\n')
  const lines = usageLines(config)
  const usage = lines.length
    ? `\n<section>\n<h2>Usage prices</h2>\n<ul>\n${lines.map(line => `<li>${safe(line)}</li>`).join('\n')}\n</ul>\n</section>`
    : ''
  const credits = creditLine(config)
  return `<main id="content" class="pricing">
<h1>Spool Cloud pricing</h1>
<p>Local stays free and needs no account. Signing in alone does not start a hosted factory. <a href="/contact?topic=spool-cloud">Ask about the private beta</a>.</p>
<p>A year is ${safe(config.annual_months_charged)} months of the monthly price.</p>
<p>Bring your own compute is not billed. Each attempt a hosted factory starts counts as an agent run even on your own computer. Outcome charging is off.</p>
${plans}${usage}${credits ? `\n<p>${safe(credits)}</p>` : ''}
</main>`
}

export function markdown(config) {
  const plans = config.plans.map(plan => {
    const names = envNames(plan)
    const stripe = names.length ? ` Stripe prices come from ${names.join(' and ')}.` : ' This plan has no Stripe price.'
    return `## ${plan.name}

${priceLine(plan)}. ${included(plan)} Hosted factory: ${yesNo(plan.hosted_factory)}. Failover: ${yesNo(plan.failover)}. Outcome charging: ${plan.billing.outcome ? 'on' : 'off'}.${stripe}`
  }).join('\n\n')
  const lines = usageLines(config)
  const usage = lines.length ? `\n\n## Usage prices\n\n${lines.map(line => `- ${line}`).join('\n')}` : ''
  const credits = creditLine(config)
  return `# Spool Cloud pricing

Local stays free and needs no account. Signing in alone does not start a hosted factory. [Ask about the private beta](https://spoolsf.com/contact?topic=spool-cloud).

A year is ${config.annual_months_charged} months of the monthly price.

Bring your own compute is not billed. Each attempt a hosted factory starts counts as an agent run even on your own computer. Outcome charging is off.

${plans}${usage}${credits ? `\n\n${credits}` : ''}
`
}
