// Receipt candidate for a disposable PostgreSQL database. No connector, endpoint,
// deployment or provider call. The harness injects a transaction-scoped Spool SQL store.
import { expectedReference,opaqueScope } from './reference.mjs'
import { createHash } from 'node:crypto'
import { Held, check, id, time, validate } from './terms.mjs'
export { Archive, Held } from './terms.mjs'
const hash = raw => createHash('sha256').update(raw).digest('hex')
// Ordinary Postgres reads preserve int8 as canonical decimal strings; the
// dedicated transaction adapter exposes exact numbers. Reconcile only the
// two schema-defined positive bigint fields needed by scoped replay. Never
// accept coercion, rounding, sign/whitespace, an unsafe integer or null.
function replayInt8(value) {
  const text = typeof value === 'string'
  const exact = text && /^[1-9][0-9]*$/.test(value) ? Number(value) : value
  check(Number.isSafeInteger(exact) && exact > 0 && (!text || String(exact) === value),'unverified prior scope')
  return exact
}

export class Receipts {
  #db
  #archive
  #storeFor
  #store
  #scope
  constructor(db, archive, storeFor, scope) {
    check(opaqueScope(scope),'invalid opaque scope')
    this.#scope = scope
    this.#db = db
    this.#archive = archive
    this.#storeFor = storeFor
    this.#store = storeFor(db)
  }
  #tx(fn) {
    return this.#db.transaction(tx => fn(new Receipts(tx,this.#archive,this.#storeFor,this.#scope)))
  }
  async #rows(sql, ...args) { return (await this.#db.query(sql,args)).rows }
  async #one(sql, ...args) { return (await this.#rows(sql,...args))[0] }

  // All identifiers and field names are hard-coded here. Preserve the provenance of
  // the first fact even when an equivalent fact later has another event ID or time.
  async #insert(table, fact, provenance={}) {
    const all = {...fact,...provenance}
    const names = Object.keys(all)
    const placeholders = names.map((_,i) => '$' + (i+1))
    const inserted = await this.#one('INSERT INTO review_' + table + '(' + names.join(',') +
      ') VALUES (' + placeholders.join(',') + ') ON CONFLICT DO NOTHING RETURNING 1',...Object.values(all))
    if (inserted) return true
    const where = Object.keys(fact).map((k,i)=>k + ' IS NOT DISTINCT FROM $' + (i+1))
    check(await this.#one('SELECT 1 FROM review_' + table + ' WHERE ' + where.join(' AND '), ...Object.values(fact)),
      table + ' conflict')
    return false
  }

  // The base schema does not require unique Stripe IDs. Never choose a tenant by
  // array position, webhook metadata or a first matching row.
  async #binding(owner,customer,sub=null,lock=false) {
    const rows = await this.#rows(`SELECT * FROM billing_customers
      WHERE user_id=$1 OR stripe_customer_id=$2 OR stripe_subscription_id=$3
      ORDER BY user_id` + (lock ? ' FOR UPDATE' : ''), owner,customer,sub)
    const row = rows[0]
    check(rows.length === 1 && row.user_id === owner && row.stripe_customer_id === customer &&
      (!sub || !row.stripe_subscription_id || row.stripe_subscription_id === sub),'customer binding mismatch')
    return row
  }
  #terms(row) {
    check(row,'no accepted offer')
    const terms = JSON.parse(row.terms)
    const known = this.#archive.quote(row.owner,row.customer,terms)
    check(known.digest === row.digest && JSON.stringify(known) === row.terms &&
      row.mode === (terms.mode ?? 'standard') && row.subtotal === terms.unit*terms.seats,'offer no longer verified')
    return terms
  }

  async #reference(row,event) {
    if (!opaqueScope(this.#scope)) return row.owner
    const binding=await this.#one(`SELECT account,owner,customer,request,session,digest,reference
      FROM review_intent_binding WHERE account=$1 AND owner=$2 AND customer=$3`,
      this.#scope.accountId,this.#scope.owner,this.#scope.customer)
    return expectedReference(this.#scope,row,binding,event)
  }
  async replay(raw) {
    const event = JSON.parse(raw)
    const prior = await this.#one('SELECT * FROM review_seen WHERE event=$1',event.id)
    if (!prior) return null
    check(prior.fingerprint === hash(raw),'event id conflict')
    if (this.#scope) {
      // review_seen itself has no owner or offer identity. Require a positive
      // immutable provenance link from the same event, plus the current fixed
      // owner/customer's independently validated archive offer. Never infer
      // scope from event fingerprint or caller-provided metadata alone.
      const obj = event.data?.object
      check(obj?.customer === this.#scope.customer && prior.livemode === false,'unverified prior scope')
      const row = await this.#one('SELECT * FROM review_offer WHERE customer=$1',this.#scope.customer)
      check(row?.owner === this.#scope.owner && row.customer === this.#scope.customer,'unverified prior scope')
      const verified = {...row,accepted:replayInt8(row.accepted),subtotal:replayInt8(row.subtotal)}
      const terms = this.#terms(verified)
      const {kind,sub} = validate(event,verified,terms,await this.#reference(verified,event))
      await this.#binding(row.owner,row.customer,sub)
      let linked
      if (kind === 'paid') linked = await this.#one(
        'SELECT 1 FROM review_paid WHERE event=$1 AND owner=$2 AND sub=$3',event.id,row.owner,sub)
      else if (kind === 'invoice' || kind === 'subscription') linked = await this.#one(
        'SELECT 1 FROM review_evidence WHERE event=$1 AND owner=$2 AND sub=$3 AND kind=$4',event.id,row.owner,sub,kind)
      else if (kind === 'closed') linked = await this.#one(
        'SELECT 1 FROM review_closed WHERE event=$1 AND owner=$2 AND sub=$3',event.id,row.owner,sub)
      check(linked,'unverified prior scope')
    }
    return {duplicate:true,decision:prior.decision}
  }
  // Called only after the unmodified webhook handler authenticated these same bytes.
  // Reserve the event before any fact. Failed SQL rolls back the claim as well.
  async receive(raw,receivedAt) {
    const event = JSON.parse(raw)
    const {id:key, created, livemode} = event
    check(id(key) && time(created) && time(receivedAt) && created <= receivedAt &&
      livemode === false && (event.object === undefined || event.object === 'event'), 'not a dated fixture event')
    const result=await this.#tx(async tx => {
      if (opaqueScope(tx.#scope)) {
        // Before permanent event reservation: scope/binding must already exist.
        // Unbound or mismatched events hold without creating a replay tombstone.
        const row=await tx.#one('SELECT * FROM review_offer WHERE customer=$1 FOR UPDATE',tx.#scope.customer)
        try {
          check(row,'missing scoped intent binding')
          await tx.#reference(row,event)
        } catch (error) {
          if (!(error instanceof Held)) throw error
          // Only a read-only preclaim rejection, never a SQL error or unknown
          // transaction outcome. No event tombstone has been written.
          return {preclaimConflict:true}
        }
      }
      const won = await tx.#one(`INSERT INTO webhook_events(id,received_at) VALUES ($1,$2)
        ON CONFLICT DO NOTHING RETURNING id`,key,receivedAt)
      if (!won) {
        const prior = await tx.replay(raw)
        check(prior,'unverified prior event')
        return prior
      }
      await tx.#db.exec('SAVEPOINT facts')
      let decision
      try { decision = await tx.#apply(event) }
      catch (e) {
        if (!(e instanceof Held)) throw e
        await tx.#db.exec('ROLLBACK TO SAVEPOINT facts')
        decision = 'held: ' + e.message
      }
      await tx.#db.exec('RELEASE SAVEPOINT facts')
      await tx.#insert('seen',{event:key,fingerprint:hash(raw),livemode,decision})
      return {duplicate:false,decision}
    })
    // A real transaction adapter masks callback errors. Surface the domain
    // rejection only after the no-write transaction has confirmed completion.
    // Unknown COMMIT, rollback, connection or SQL failure still propagates.
    if(result.preclaimConflict===true)throw new Held('scoped intent conflict')
    return result
  }
  async #apply(event) {
    const obj = event.data?.object
    check(id(obj?.customer) && id(obj.id),'missing ownership')
    const row = await this.#one('SELECT * FROM review_offer WHERE customer=$1 FOR UPDATE',obj.customer)
    const terms = this.#terms(row)
    const {owner} = row
    check(!this.#scope || (owner === this.#scope.owner && row.customer === this.#scope.customer),'outside fixture scope')
    const ref=await this.#reference(row,event)
    const {kind,sub,...fact} = validate(event,row,terms,ref)
    const binding = await this.#binding(owner,row.customer,sub,true)
    const paid = await this.#one('SELECT * FROM review_paid WHERE owner=$1',owner)
    check(!paid || paid.sub === sub,'other subscription')
    const closed = await this.#one('SELECT 1 FROM review_closed WHERE owner=$1 AND sub=$2',owner,sub)
    const turn = await this.#one('SELECT ended FROM subscription_events WHERE subscription_id=$1 FOR UPDATE',sub)
    const origin = {event:event.id,at:event.created}
    if (kind === 'closed') {
      if (!closed) {
        await this.#insert('closed',{owner,sub},origin)
        if (binding.stripe_subscription_id === sub) {
          const prev = await this.#store.entitlement(owner)
          await this.#store.saveEntitlement({...prev,status:'canceled',at:event.created,until_at:0,ended:true})
          check((await this.#store.entitlement(owner))?.status === 'canceled','cancellation not saved')
        }
      }
      return 'closed'
    }
    check(!closed && !turn?.ended,'ended subscription')
    if (kind === 'unpaid') return 'awaiting payment'
    if (kind === 'paid') {
      await this.#insert('paid',{owner,sub,...fact},{event:event.id})
    } else {
      const prior = await this.#one('SELECT item,finish FROM review_evidence WHERE owner=$1 AND sub=$2 AND start=$3',
        owner,sub,fact.start)
      check(!prior || (prior.item === fact.item && prior.finish === fact.finish),'line or period mismatch')
      await this.#insert('evidence',{owner,sub,kind,...fact},origin)
    }
    // Managed proof covers this single initial, tax-exclusive invoice only. Require
    // matching links even if the checkout, invoice and subscription arrive backwards.
    if (row.mode === 'managed') {
      const links = await this.#rows(`SELECT initial_invoice AS id, tax, total FROM review_paid WHERE owner=$1 AND sub=$2
        UNION ALL SELECT coalesce(invoice,linked_invoice), tax, total FROM review_evidence WHERE owner=$1 AND sub=$2`,owner,sub)
      check(new Set(links.map(x => x.id)).size === 1 &&
        new Set(links.filter(x=>x.tax !== null).map(x=>x.tax)).size <= 1 &&
        new Set(links.filter(x=>x.total !== null).map(x=>x.total)).size <= 1,'managed invoice mismatch')
    }
    const matches = await this.#rows(`SELECT i.invoice,i.start,i.finish,i.item,i.subtotal,i.tax,i.total,s.at
        FROM review_evidence i JOIN review_evidence s USING (owner,sub,start,finish,item)
        JOIN review_paid p USING (owner,sub)
        WHERE i.owner=$1 AND i.sub=$2 AND i.kind='invoice' AND s.kind='subscription'
          AND (i.subtotal,i.tax,i.total)=(p.subtotal,p.tax,p.total)
          AND (p.initial_invoice IS NULL OR (i.invoice=p.initial_invoice AND s.linked_invoice=i.invoice))
        ORDER BY i.start`,owner,sub)
    let added = 0
    for (const {at,...receipt} of matches) {
      const other = await this.#one(`SELECT 1 FROM review_receipt WHERE owner=$1 AND invoice<>$2
        AND start<$3 AND finish>$4`,owner,receipt.invoice,receipt.finish,receipt.start)
      check(!other,'overlapping periods')
      if (await this.#insert('receipt',{...receipt,owner,sub,digest:row.digest})) {
        if (opaqueScope(this.#scope)) await this.#insert('intent_receipt',{
          account:this.#scope.accountId,owner,customer:row.customer,session:row.session,
          reference:ref,digest:row.digest,invoice:receipt.invoice})
        added++
      }
    }
    if (added) await this.#project(row,terms,sub,matches.at(-1))
    return added ? 'recorded' : 'no new receipt'
  }
  async #project(row,terms,sub,latest) {
    const {owner,customer} = row
    const old = await this.#store.entitlement(owner)
    if (old?.plan) {
      check(old.status === 'active' && old.plan === terms.plan && old.interval === terms.interval &&
        Number(old.seats) === terms.seats && old.stripe_subscription_id === sub,'existing entitlement conflict')
      // Older evidence may complete history but must not shorten an existing period.
      if (Number(old.until_at) >= latest.finish) return
      check(await this.#one('SELECT 1 FROM review_receipt WHERE owner=$1 AND sub=$2 AND finish=$3',
        owner,sub,old.until_at),'unverified previous period')
    }
    // Existing Spool SQL writes the subscription watermark, account and customer link
    // in this same transaction. Respect its ordering and terminal-state guard.
    await this.#store.saveEntitlement({user_id:owner,plan:terms.plan,seats:terms.seats,interval:terms.interval,
      status:'active',stripe_customer_id:customer,stripe_subscription_id:sub,until_at:latest.finish,at:latest.at})
    const saved = await this.#store.entitlement(owner)
    check(saved?.status === 'active' && saved.stripe_subscription_id === sub &&
      Number(saved.until_at) === latest.finish,'subscription watermark conflict')
  }

}
