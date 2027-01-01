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
  if (plan.monthly_usd == null) return 'Contact our team for pricing'
  if (!plan.billing.plan) return money(plan.monthly_usd) + (plan.billing.usage ? ' base + usage' : ' for local use')
  const seat = plan.per_seat ? ' a seat' : ''
  const least = plan.per_seat && plan.min_seats > 1
    ? `. It begins with ${plan.min_seats} seats, so with ${money(plan.min_seats * plan.monthly_usd)} a month or ${money(plan.min_seats * plan.annual_usd)} a year` : ''
  return `${money(plan.monthly_usd)}${seat} a month, or ${money(plan.annual_usd)}${seat} a year${least}`
}

const yesNo = value => (value ? 'yes' : 'no')

const METER_NAMES = { hosted_factory_hour: 'Hosted factory hour', agent_run: 'Agent run', compute_minute: 'Compute minute' }

// A unit price can have more than two places. Show all of them, and never only one.
function unitMoney(amount) {
  return typeof amount === 'number' && /\.\d$/.test(String(amount)) ? `$${amount}0` : money(amount)
}

function rates(config) {
  return Object.entries(config.overage_usd ?? {}).map(([meter, overage]) => {
    const name = Object.hasOwn(METER_NAMES, meter) ? METER_NAMES[meter] : meter
    const unit = config.meters?.[meter]?.unit
    const per = unit ? ` per ${unit}` : ''
    const extra = unitMoney(overage), payg = unitMoney(config.payg_usd?.[meter])
    return { name, extra, payg, line: `${name}: ${extra}${per} over what a plan includes, ${payg}${per} pay as you go.` }
  })
}

function creditLine(config) {
  const packs = (config.credit_packs_usd ?? []).map(money)
  if (!packs.length) return ''
  const last = packs.pop()
  return `Credit packs: ${packs.length ? `${packs.join(', ')} and ${last}` : last}.`
}

const choices = [
  {
    title: 'Local', price: 'Free and open source',
    about: 'Run the MIT-licensed app or CLI on your computer. Local Spool needs no account.',
    href: '/#get', action: 'Download Spool',
    drawing: 'M17 46V14q0-5 5-5h52q5 0 5 5v32M9 46h78l-5 7q-2 2-6 2H20q-4 0-6-2Z',
  },
  {
    title: 'Spool Cloud', price: 'Pay as you go, Pro or Team', beta: true,
    about: 'An always-on factory assigns jobs to your agents and checks their work while your laptop is closed.',
    href: '/contact?topic=spool-cloud', action: 'Ask about the private beta',
    drawing: 'M28 53a16 16 0 0 1-2-32 23 23 0 0 1 44 3 14.5 14.5 0 0 1 0 29Z',
  },
  {
    title: 'Enterprise & GovCon', price: 'Custom pricing',
    about: 'Talk to our forward-deployed engineers about higher limits, deployment and infrastructure support.',
    href: '/contact', action: 'Contact our team',
    drawing: 'M26 43V11h44v32M12 54V24h14m44 0h14v30M8 54h80M38 54V43h20v11',
  },
]
const access = 'Spool Cloud is a paid service in private beta. Public signup is closed. Signing in alone does not start a hosted factory.'
const metering = 'Bring your own compute is not billed. Each attempt a hosted factory starts counts as an agent run even on your own computer.'
const compute = 'Factory hours count while the hosted factory runs. Only Spool-provided workers use compute minutes. Outcome charging is off.'
const annual = config => `A year of Pro or Team costs ${config.annual_months_charged} monthly payments. Allowances renew each month.`
const support = { community: 'Community support.', email: 'Email support.', named: 'A named support contact.' }

function terms(plan) {
  const names = [plan.stripe_price_monthly_env, plan.stripe_price_annual_env].filter(Boolean)
  return [
    priceLine(plan) + '.', included(plan),
    `Hosted factory: ${yesNo(plan.hosted_factory)}. Failover: ${yesNo(plan.failover)}. Outcome charging: ${plan.billing.outcome ? 'on' : 'off'}.`,
    support[plan.support],
    names.length ? `Stripe prices come from ${names.join(' and ')}.` : '',
  ].filter(Boolean)
}

function choice({ title, price, about, href, action, drawing, beta }) {
  return `<article${beta ? ' class="hosted"' : ''}>
<svg aria-hidden="true" viewBox="0 0 96 64" width="96" height="64">
<path d="${drawing}"/>
<path class="thread" d="M48 27c-10-15-18-3-12 3 8 8 14-14 23-8"/>
<path class="thread-end" d="M59 22c7 5-1 20-11 5"/>
</svg>
${beta ? '<span>Private beta</span>' : ''}
<h2>${safe(title)}</h2>
<p class="offer">${safe(price)}</p>
<p>${safe(about)}</p>
<a href="${safe(href)}">${safe(action)}</a>
</article>`
}

function cloudPlan(plan, prices) {
  const row = plan.included, usageOnly = !plan.billing.plan
  const seat = plan.per_seat ? ' a seat' : ''
  const amount = usageOnly ? '<strong>Metered</strong>' : `<strong>${safe(money(plan.monthly_usd))}</strong>${seat} a month`
  const year = usageOnly ? priceLine(plan) : `${money(plan.annual_usd)}${seat} a year`
  const seats = plan.per_seat ? `From ${plan.min_seats} seats at ${money(plan.min_seats * plan.monthly_usd)} a month or ${money(plan.min_seats * plan.annual_usd)} a year` : `${row.seats} seat${row.seats === 1 ? '' : 's'}`
  const repos = `${row.linked_repos} linked repos${plan.per_seat ? ' for the team' : ''}`
  const scope = usageOnly ? 'Billed from the first unit' : plan.per_seat ? 'Included monthly per seat' : 'Included monthly'
  const units = usageOnly ? prices.map(({ payg, name }) => [payg, 'per ' + name.toLowerCase()]) : [
    [row.hosted_factory_hours, 'hosted factory hours'],
    [row.agent_runs, 'agent runs'],
    [row.compute_minutes.toLocaleString('en-US'), 'compute minutes'],
  ]
  return `<article>
<h3>${safe(plan.name)}</h3>
<p class="amount">${amount}</p>
<p>${safe(year)}</p>
<p class="seats">${safe(seats)}</p>
<h4>${scope}</h4>
<ul>
${units.map(([n, unit]) => `<li><b>${safe(n)}</b> ${safe(unit)}</li>`).join('\n')}
</ul>
<p class="repos">${safe(repos)}</p>
</article>`
}

export function html(config) {
  const plans = config.plans.filter(plan => plan.hosted_factory && !plan.contact)
  const prices = rates(config), credits = creditLine(config)
  return `<main id="content" class="pricing">
<header>
<h1>Spool pricing</h1>
<p>Run Spool locally for free, or compare <a href="#cloud-plans">Cloud plans</a>${prices.length ? ' and <a href="#rates">usage rates</a>' : ''}.</p>
</header>
<div class="choices" id="options" role="group" aria-label="Download and contact options" tabindex="-1">
${choices.map(choice).join('\n')}
</div>
<section aria-labelledby="cloud-plans">
<h2 id="cloud-plans">Cloud plans</h2>
<p>${access}</p>
<div class="plans">
${plans.map(plan => cloudPlan(plan, prices)).join('\n')}
</div>
<p>${safe(annual(config))} Agent subscriptions are separate.</p>
</section>
${prices.length ? `<section class="rates" aria-labelledby="rates">
<div>
<h2 id="rates">Usage prices</h2>
<p>${metering}</p>
<p>${compute}</p>
</div>
<div>
<table aria-labelledby="rates">
<thead><tr><th scope="col">Meter</th><th scope="col">Pay as you go</th><th scope="col">Overage</th></tr></thead>
<tbody>
${prices.map(({ name, payg, extra }) => `<tr><th scope="row">${safe(name)}</th><td>${safe(payg)}</td><td>${safe(extra)}</td></tr>`).join('\n')}
</tbody>
</table>
<p>Overage applies after you use the monthly allowance. ${safe(credits)}</p>
</div>
</section>` : credits ? `<p>${safe(credits)}</p>` : ''}
<details>
<summary>Plan terms and billing references</summary>
${config.plans.map(plan => `<article data-plan="${safe(plan.id)}">
<h3>${safe(plan.name)}</h3>
${terms(plan).map(line => `<p>${safe(line)}</p>`).join('\n')}
</article>`).join('\n')}
${prices.map(({ line }) => `<p>${safe(line)}</p>`).join('\n')}
</details>
<a href="#options">Back to download and contact options</a>
</main>`
}

export function markdown(config) {
  const intro = choices.map(({ title, price, about, href, action }) =>
    `- **${title}** — ${price}. ${about} [${action}](https://spoolsf.com${href}).`).join('\n')
  const plans = config.plans.map(plan => `## ${plan.name}\n\n${terms(plan).join(' ')}`).join('\n\n')
  const prices = rates(config), credits = creditLine(config)
  const usage = prices.length ? `\n\n## Usage prices\n\n${prices.map(({ line }) => `- ${line}`).join('\n')}` : ''
  return `# Spool Cloud pricing

${intro}

${access}

[Compare plans and usage rates](https://spoolsf.com/pricing) with \`Accept: text/html\`.
${annual(config)} Agent subscriptions are separate. Pay as you go has no base fee and meters every unit.

${metering} ${compute}

${plans}${usage}${credits ? `\n\n${credits}` : ''}
`
}
