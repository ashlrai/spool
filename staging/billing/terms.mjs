// Local review only. Accept only the fixed, undiscounted synthetic shapes exercised here.
import { createHash } from 'node:crypto'
const hash = value => createHash('sha256').update(JSON.stringify(value)).digest('hex')
export const id = value => typeof value === 'string' && /^[a-zA-Z0-9_-]{1,128}$/.test(value)
export const time = value => Number.isSafeInteger(value) && value > 0 && value < 253402300800
export const month = at => new Date(at * 1000).toISOString().slice(0, 7)
export class Held extends Error {}
export function check(ok, reason) { if (!ok) throw new Held(reason) }

// Fixture editions are pinned independently of the mutable sales catalog.
// V2 is the explicitly inactive control. Neither edition authorizes a sale.
const fingerprints = new Map([
  [1, '96fded4a3a4efa0e86fae40edcf891c78ccd19649121afd2207aca9104e83c12'],
  [2, '7db47532a4a0ffa11ec38308f9ece79e3ad91426423bf663e07fff9160ef5689'],
])
export class Archive {
  #offers = new Map()
  constructor(editions) {
    const bound = new Set()
    for (const { catalog, prices } of editions) {
      const version = catalog.version
      check(fingerprints.has(version) && hash(catalog) === fingerprints.get(version), 'unreviewed edition')
      for (const plan of catalog.plans.filter(p => p.checkout)) for (const interval of ['month','year']) {
        const price = prices[plan.id]?.[interval]
        const key = JSON.stringify([version, plan.id, interval])
        check(id(price) && !bound.has(price) && !this.#offers.has(key), 'ambiguous price')
        bound.add(price)
        const unit = 100 * (interval === 'month' ? plan.monthly_usd : plan.annual_usd)
        this.#offers.set(key, { version, plan:plan.id, price, interval, unit, currency:catalog.currency,
          min:plan.min_seats, max:plan.per_seat ? 1000 : 1, source:JSON.stringify(catalog) })
      }
    }
  }
  quote(owner, customer, { version, plan, interval, seats, mode='standard' }) {
    check(fingerprints.has(version) && id(plan) && id(interval), 'unknown offer')
    const item = this.#offers.get(JSON.stringify([version, plan, interval]))
    check(item && id(owner) && id(customer), 'unknown offer')
    check(Number.isSafeInteger(seats) && seats >= item.min && seats <= item.max, 'seats')
    check(mode === 'standard' || (mode === 'managed' && plan === 'team' && interval === 'month' &&
      item.currency === 'usd' && item.unit === 3900 && seats === 2), 'unsupported sale mode')
    // The original standard digest stays byte-for-byte identical. Only the explicitly
    // separate synthetic managed shape commits to additional terms.
    const terms = mode === 'standard' ? {...item,seats} : {...item,seats,mode}
    return { ...terms, digest:hash([owner, customer, terms]) }
  }
}

export function nextBoundary(start, interval) {
  const date = new Date(start * 1000)
  const day = date.getUTCDate()
  date.setUTCDate(1)
  date.setUTCMonth(date.getUTCMonth() + (interval === 'month' ? 1 : 12))
  const last = new Date(date)
  last.setUTCMonth(last.getUTCMonth() + 1, 0)
  date.setUTCDate(Math.min(day, last.getUTCDate()))
  return date.getTime() / 1000
}

function managedTax(obj) {
  const tax = obj.automatic_tax
  check(tax?.enabled === true && tax.status === 'complete' && tax.liability?.type === 'stripe', 'tax liability mismatch')
}
function priceMath(subtotal, tax, total, expected) {
  check(subtotal === expected && Number.isSafeInteger(tax) && tax >= 0 &&
    Number.isSafeInteger(total) && total === expected + tax, 'payment mismatch')
  return {subtotal,tax,total}
}

export function validate({type,created:at,data}, row, terms, expectedRef = row.owner) {
  const obj = data.object
  const {owner} = row
  const {price, plan, interval, seats, currency, unit, version} = terms
  const managed = row.mode === 'managed'
  const base = unit * seats
  const session = ['checkout.session.completed','checkout.session.async_payment_succeeded'].includes(type)
  const invoice = type === 'invoice.paid'
  const subscription = ['customer.subscription.created','customer.subscription.updated','customer.subscription.deleted'].includes(type)
  const kind = session ? 'checkout.session' : invoice ? 'invoice' : 'subscription'
  check(session || invoice || subscription, 'unsupported event')
  check(at >= row.accepted, 'event predates acceptance')
  check((!managed && obj.livemode === undefined || obj.livemode === false) &&
    (!managed && obj.object === undefined || obj.object === kind), 'object type or mode mismatch')
  const expected = {user_id:owner,plan_id:plan,interval,offer_version:String(version),offer_digest:row.digest}
  const md = invoice ? obj.parent?.subscription_details?.metadata : obj.metadata
  for (const [name,value] of Object.entries(expected)) {
    check((!managed && md?.[name] === undefined || md?.[name] === value) &&
      (obj.metadata?.[name] === undefined || obj.metadata[name] === value), 'metadata mismatch')
  }
  if (!managed) {
    check((obj.managed_payments === undefined || obj.managed_payments?.enabled === false) &&
      (obj.automatic_tax === undefined || obj.automatic_tax?.enabled === false), 'unexpected managed or tax mode')
  } else {
    check(obj.managed_payments === undefined || obj.managed_payments?.enabled === true,'managed mode mismatch')
    if (obj.automatic_tax !== undefined) managedTax(obj)
  }
  const sub = session ? obj.subscription : invoice ? obj.parent?.subscription_details?.subscription : obj.id
  check(id(sub), 'missing subscription')
  if (type === 'customer.subscription.deleted' || (subscription && ['canceled','incomplete_expired'].includes(obj.status)))
    return {kind:'closed',sub}

  if (session) {
    check(obj.id === row.session && obj.mode === 'subscription' && obj.client_reference_id === expectedRef, 'checkout mismatch')
    check(time(obj.created) && obj.created >= row.accepted && obj.created <= at, 'checkout time mismatch')
    if (obj.payment_status === 'unpaid') return {kind:'unpaid',sub}
    check(obj.payment_status === 'paid' && obj.currency === currency &&
      (obj.status === 'complete' || !managed && obj.status === undefined), 'payment mismatch')
    if (managed) {
      check(obj.managed_payments?.enabled === true && id(obj.invoice), 'managed checkout mismatch')
      // The signed session in this proof is unexpanded. Never silently ignore a
      // contradictory expanded price, adjustable quantity or second line.
      check(obj.line_items === undefined, 'unsupported checkout expansion')
      managedTax(obj)
      check(obj.total_details?.amount_discount === 0 && obj.total_details.amount_shipping === 0, 'unsupported adjustments')
    } else {
      check((obj.amount_subtotal === undefined || obj.amount_subtotal === base) &&
        (obj.total_details === undefined || obj.total_details?.amount_tax === 0 &&
          obj.total_details.amount_discount === 0 && obj.total_details.amount_shipping === 0), 'unexpected adjustments')
    }
    const money = priceMath(managed ? obj.amount_subtotal : base, managed ? obj.total_details.amount_tax : 0, obj.amount_total, base)
    return {kind:'paid',sub, initial_invoice:managed ? obj.invoice : null,...money}
  }

  const list = invoice ? obj.lines : obj.items
  check(list?.has_more === false && Array.isArray(list.data) && list.data.length === 1, 'ambiguous lines')
  const line = list.data[0]
  check(line?.quantity === seats, 'quantity mismatch')
  let start, finish, item, money = {subtotal:null,tax:null,total:null}
  if (invoice) {
    const details = line.parent?.subscription_item_details
    check(obj.status === 'paid' && obj.amount_remaining === 0 &&
      obj.amount_due === obj.amount_paid && obj.currency === currency && line.currency === currency &&
      line.amount === base && obj.parent?.type === 'subscription_details' &&
      line.parent?.type === 'subscription_item_details' && details?.proration === false && details.subscription === sub &&
      line.pricing?.type === 'price_details' && line.pricing.price_details?.price === price, 'invoice mismatch')
    if (managed) {
      managedTax(obj)
      const taxes = obj.total_taxes
      check([obj.discounts,obj.total_discount_amounts,line.discount_amounts].every(x =>
        x === undefined || Array.isArray(x) && x.length === 0) &&
        [obj.starting_balance,obj.ending_balance,obj.amount_shipping].every(x=>x === undefined || x === 0),
        'unsupported invoice adjustments')
      const decimal = line.pricing.unit_amount_decimal
      check(decimal === undefined || typeof decimal === 'string' && decimal.replace(/\.0+$/,'') === String(unit),
        'invoice unit mismatch')
      check(obj.billing_reason === 'subscription_create' && Array.isArray(taxes) && taxes.length === 1 &&
        taxes[0]?.tax_behavior === 'exclusive' && taxes[0].taxability_reason === 'standard_rated' &&
        obj.total === obj.amount_paid, 'unsupported invoice tax or reason')
      money = priceMath(obj.subtotal,taxes[0].amount,obj.total,base)
    } else {
      check((obj.subtotal === undefined || obj.subtotal === base) && (obj.total === undefined || obj.total === base) &&
        (obj.total_taxes === undefined || (Array.isArray(obj.total_taxes) && !obj.total_taxes.length)), 'unexpected invoice tax')
      money = priceMath(base,0,obj.amount_paid,base)
    }
    start = line.period?.start
    finish = line.period?.end
    item = details.subscription_item
  } else {
    const p = line.price
    check(obj.status === 'active' && p?.id === price && p.unit_amount === unit && p.currency === currency &&
      p.recurring?.interval === interval && p.recurring.interval_count === 1 &&
      (p.recurring.usage_type === 'licensed' || !managed && p.recurring.usage_type === undefined), 'subscription mismatch')
    if (managed) check(id(obj.latest_invoice), 'missing initial invoice')
    start = line.current_period_start
    finish = line.current_period_end
    item = line.id
  }
  check(id(item) && time(start) && time(finish) && finish === nextBoundary(start, interval) &&
    start >= row.accepted && at >= start, 'period mismatch')
  return {kind:invoice ? 'invoice' : 'subscription',sub,start,finish,item,invoice:invoice ? obj.id : null,
    linked_invoice:managed && !invoice ? obj.latest_invoice : null, ...money}
}
