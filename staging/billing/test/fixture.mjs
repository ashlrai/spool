// Synthetic only; exact original archived offer and event construction.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {createHash} from 'node:crypto'
import {sha256} from '../../../site/lib/cloud.mjs'
import {Archive} from '../terms.mjs'
import {from,current,managed} from './managed.mjs'
const text = readFileSync(new URL('./catalog-v1.json', import.meta.url), 'utf8')
assert.equal(sha256(text), '1dc22cc8641078ee93797d61036e10b6185edda4785f3ea8d4a043d1606f2cf6')
export const v1 = JSON.parse(text)
export const inactive = structuredClone(v1)
inactive.version = 2
inactive.plans.find(p => p.id === 'pro').included.compute_minutes = 1000
inactive.plans.find(p => p.id === 'team').included.compute_minutes = 2000
export const start = Date.UTC(2027, 0, 1) / 1000
const prices = v => Object.fromEntries(['pro','team'].map(plan =>
  [plan, {month:'price_fixture_' + v + '_' + plan + '_month', year:'price_fixture_' + v + '_' + plan + '_year'}]))
export const editions = [{catalog:v1, prices:prices(1)}, {catalog:inactive, prices:prices(2)}]
export function evidence(owner, pick, session, from = start, until = Date.UTC(2027,1,1) / 1000) {
  const {version, plan, seats, interval} = pick
  const edition = editions.find(o => o.catalog.version === version)
  const source = edition.catalog.plans.find(p => p.id === plan)
  const cents = (interval === 'month' ? source.monthly_usd : source.annual_usd) * 100
  const sub = 'sub_' + owner, customer = 'cus_' + owner, item = 'si_' + owner
  const price = edition.prices[plan][interval]
  const metadata = {user_id:owner,plan_id:plan,interval}
  const make = (type, object, created) => ({id:'evt_' + owner + '_' + created + '_' + type.replaceAll('.','_'),
    type, created, livemode:false, data:{object:{...object,customer}}})
  return {
    checkout:make('checkout.session.completed',{id:session, client_reference_id:owner, subscription:sub,
      metadata:{...metadata}, mode:'subscription', created:start, payment_status:'paid', currency:'usd', amount_total:cents*seats},start+2),
    subscription:make(from === start ? 'customer.subscription.created' : 'customer.subscription.updated',
      {id:sub,status:'active',metadata:{...metadata},items:{has_more:false,data:[
        {id:item,quantity:seats,current_period_start:from,current_period_end:until,
          price:{id:price,unit_amount:cents,currency:'usd',recurring:{interval,interval_count:1}}},
      ]}},from+1),
    invoice:make('invoice.paid',{id:'in_' + owner + '_' + from, status:'paid', amount_paid:cents*seats,
      amount_due:cents*seats,amount_remaining:0,currency:'usd',parent:{type:'subscription_details',subscription_details:{subscription:sub}},
      lines:{has_more:false,data:[{quantity:seats,amount:cents*seats,currency:'usd',period:{start:from,end:until},
        pricing:{type:'price_details',price_details:{price}},
        parent:{type:'subscription_item_details',subscription_item_details:{subscription:sub,subscription_item:item,proration:false}}}]}},from+3),
  }
}
const digest=raw=>createHash('sha256').update(raw).digest('hex')
export const archive=new Archive(editions)
export const now=current,receivedAt=Math.floor(now()/1000)
const pick={version:1,plan:'team',interval:'month',seats:2,mode:'managed'}
export const terms=archive.quote('pair','cus_pair',pick)
export const selection={...pick,accepted:terms.digest}
const requestId='attempt_1'
const session='cs_'+digest(JSON.stringify(['pair',requestId,'cus_pair'])).slice(-24)
export const accepted={owner:'pair',customer:'cus_pair',request:requestId,at:from,session,price:terms.price,mode:'managed'}
export const trio=managed(evidence,selection,session)
assert.equal(trio.invoice.id,'evt_fixture_invoice')
assert.equal(trio.invoice.data.object.id,'in_pair_1798862275')
assert.equal(trio.invoice.data.object.customer,'cus_pair')
assert.equal(trio.subscription.data.object.id,'sub_pair')
for(const md of [trio.checkout.data.object.metadata,trio.subscription.data.object.metadata,trio.invoice.data.object.parent.subscription_details.metadata]){
  assert.equal(md.offer_digest,terms.digest)
  assert.equal(md.offer_version,String(selection.version))
}
