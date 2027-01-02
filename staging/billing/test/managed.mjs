// Sanitized facts only. Invent all identifiers and metadata, including the item, invoice
// and the checkout-to-invoice links. No capture of Stripe payloads or customer details.
export const from = 1798862275
export const until = 1801540675
export const current = () => (from + 86400) * 1000

export function managed(evidence, pick, session) {
  const events = evidence('pair', pick, session, from, until)
  const {checkout, subscription, invoice} = events
  const bill = invoice.data.object
  const subscriptionId = subscription.data.object.id
  const metadata = {user_id:'pair', plan_id:'team', interval:'month',
    offer_version:String(pick.version), offer_digest:pick.accepted}
  const tax = () => ({enabled:true, status:'complete', liability:{type:'stripe'}})
  for (const [key, event] of Object.entries(events)) {
    event.id = 'evt_fixture_' + key
    event.object = 'event'
    event.data.object.livemode = false
  }
  checkout.created = from + 2
  Object.assign(checkout.data.object, {
    object:'checkout.session', status:'complete', created:from, metadata:{...metadata}, invoice:bill.id,
    amount_subtotal:7800, total_details:{amount_discount:0, amount_shipping:0, amount_tax:673},
    amount_total:8473, managed_payments:{enabled:true}, automatic_tax:tax(),
  })
  subscription.type = 'customer.subscription.created'
  Object.assign(subscription.data.object, {
    object:'subscription', metadata:{...metadata}, latest_invoice:bill.id,
  })
  subscription.data.object.items.data[0].price.recurring.usage_type = 'licensed'
  Object.assign(bill, {
    object:'invoice', billing_reason:'subscription_create', amount_paid:8473, amount_due:8473,
    subtotal:7800, total:8473, automatic_tax:tax(),
    total_taxes:[{amount:673,tax_behavior:'exclusive',taxability_reason:'standard_rated'}],
    parent:{type:'subscription_details',subscription_details:{subscription:subscriptionId, metadata:{...metadata}}},
  })
  return events
}
