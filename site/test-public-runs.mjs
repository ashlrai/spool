import test from 'node:test'
import assert from 'node:assert/strict'
import { approvedRunProducers, publicRunReceipt, runMarkdown, runGraph, decorateRunHtml } from './public-runs.mjs'

const producer = 'a'.repeat(40), branch = 'b'.repeat(40), now = Date.parse('2026-12-25T12:00:00Z')
const valid = {
  version:1, repository:'ashlrai/spool', scope:'ashlr_public_build', metric:'distinct_observed_job_runs',
  consent_epoch:'ashlr-public-build-v1', coverage_since_utc:'2026-12-23T08:00:00Z', observed_through_utc:'2026-12-25T10:00:00Z',
  status:'complete', count:7, daily:[{day:'2026-12-23',count:2},{day:'2026-12-24',count:0},{day:'2026-12-25',count:5}],
  source_code_commit:producer, receipt_generated_at:'2026-12-25T11:00:00Z',
}
const read = (value=valid, allowed=[producer], at=now, ref=branch) => publicRunReceipt(JSON.stringify(value),ref,allowed,at)

test('only the reviewed build producer and complete contiguous UTC scope qualify', () => {
  assert.deepEqual(approvedRunProducers, [])
  assert.equal(read(valid,approvedRunProducers),null)
  const r = read()
  assert.equal(r.count,7)
  assert.deepEqual(r.daily,valid.daily)
  assert.equal(r.stale,false)
  assert.equal(read(valid,[branch]),null)
  assert.equal(read(valid,[producer],now,'not a sha'),null)
  for (const change of [
    {repository:'another/project'},{scope:'customer'},{consent_epoch:'other'},{metric:'calls'},
    {status:'unavailable'},{status:'complete',count:null},{count:8},{count:-1},{count:Infinity},
    {coverage_since_utc:'2026-02-30T00:00:00Z'},{observed_through_utc:'2026-12-26T10:00:00Z'},
    {receipt_generated_at:'2026-12-25T09:00:00Z'},{receipt_generated_at:'2026-12-25T13:00:00Z'},
    {daily:[valid.daily[0],valid.daily[2]]},{daily:[valid.daily[0],valid.daily[0],valid.daily[2]]},
    {daily:[...valid.daily,{day:'2026-12-26',count:0}]},{daily:[{...valid.daily[0],account:'PRIVATE'},...valid.daily.slice(1)]},
    {worker:'PRIVATE'},{source_code_commit:'<script>'},
  ]) assert.equal(read({...valid,...change}),null,JSON.stringify(change))
  assert.equal(publicRunReceipt('malformed',branch,[producer],now),null)
  assert.equal(publicRunReceipt('x'.repeat(512001),branch,[producer],now),null)
})

test('a repeated receipt field cannot override scope, consent or missing evidence', () => {
  const raw = JSON.stringify(valid,null,2)
  assert.deepEqual(publicRunReceipt(raw,branch,[producer],now),read())
  for (const duplicate of [
    raw.replace('"scope"', '"scope":"customer", $&'),
    raw.replace('"consent_epoch"', '"consent_\\u0065poch" : "revoked", $&'),
    raw.replace('"source_code_commit"', '"source_code_commit":null, $&'),
    raw.replace('"status"', '"status":"unavailable", $&'),
    raw.replace('"count": 0', '"count": null, $&'),
  ]) {
    assert.deepEqual(JSON.parse(duplicate),valid)
    assert.equal(publicRunReceipt(duplicate,branch,[producer],now),null)
  }
})

test('only unsigned integer tokens can supply the version or a measured count', () => {
  const raw = JSON.stringify(valid)
  for (const [field, replacement] of [
    ['"count":0','"count":1e-999'],
    ['"count":0','"count":-0'],
    ['"count":2','"count":2.0000000000000001'],
    ['"count":7','"count":6.9999999999999999'],
    ['"count":7','"count":7e0'],
    ['"count":7','"count":7.0'],
    ['"version":1','"version":1.0000000000000001'],
  ]) {
    const wire = raw.replace(field, replacement)
    assert.notEqual(wire, raw)
    assert.equal(JSON.stringify(JSON.parse(wire)), raw)
    const receipt = publicRunReceipt(wire,branch,[producer],now)
    assert.equal(receipt,null,replacement)
    assert.equal(runGraph(receipt),'')
    assert.equal(runMarkdown(receipt),runMarkdown(null))
  }
})

test('the chart shows first confirmed executions across a UTC midnight cutoff', () => {
  // Expected producer output: sent on the 23rd, first ran on the 24th.
  // On the 25th the job resumed and a distinct job reused its display ID.
  const daily = [{day:'2026-12-23',count:0},{day:'2026-12-24',count:1},{day:'2026-12-25',count:1}]
  const first = {...valid,observed_through_utc:'2026-12-25T00:00:00Z',count:1,daily:daily.slice(0,2)}
  assert.equal(read(first).count,1)
  assert.equal(read({...first,count:2,daily}),null)
  const latest = read({...valid,count:2,daily})
  const text = runMarkdown(latest), graph = runGraph(latest)
  assert.match(text,/\*\*2 observed runs\*\*/)
  assert.match(text,/first confirmed agent execution/)
  assert.match(text,/\| 2026-12-23 \| 0 \|\n\| 2026-12-24 \| 1 \|\n\| 2026-12-25 \| 1 \|/)
  assert.match(graph,/Cumulative observed runs, 2 by the dated cutoff/)
  assert.match(graph,/Daily first confirmed executions/)
  assert.doesNotMatch(text+graph,/first dispatch/i)
})

test('missing or unapproved receipt exposes no number and no private values', () => {
  const text = runMarkdown(null)
  assert.match(text,/Historical runs are unknown, not zero/)
  assert.doesNotMatch(text,/observed runs\*\*|PRIVATE/)
  assert.equal(runGraph(null),'')
  assert.equal(decorateRunHtml('<p>unchanged</p>',null),'<p>unchanged</p>')
})

test('a qualified dated snapshot replaces a total, never adds another snapshot', () => {
  const a=read(), b=read({...valid,count:9,daily:[...valid.daily.slice(0,-1),{day:'2026-12-25',count:7}]})
  assert.equal(a.count,7)
  assert.equal(b.count,9)
  const text=runMarkdown(b)
  assert.match(text,/\*\*9 observed runs\*\*/)
  assert.doesNotMatch(text,/16 observed runs/)
  assert.ok(text.includes('https://github.com/ashlrai/spool/blob/'+branch+'/runs.json'))
  assert.ok(text.includes('https://github.com/ashlrai/spool/commit/'+producer))
  assert.match(text,/2026-12-23T08:00:00Z to 2026-12-25T10:00:00Z/)
  assert.match(text,/Earlier runs are unknown/)
  assert.match(text,/\| 2026-12-24 \| 0 \|/)
  const graph=runGraph(b)
  assert.equal((graph.match(/<svg /g)||[]).length,2)
  assert.match(graph,/Cumulative observed runs, 9/)
  assert.match(graph,/Daily first observed runs/)
  assert.match(graph,/2026-12-24: 0 observed runs/)
  assert.ok(!graph.includes('PRIVATE'))
  const html='<h2 id="observed-agent-runs">Observed agent runs</h2><p>Count</p><table></table>'
  const decorated=decorateRunHtml(html,b)
  assert.ok(decorated.indexOf('<figure')<decorated.indexOf('<table>'))
  assert.equal(decorateRunHtml('<p>Different topic</p>',b),'<p>Different topic</p>')
})

test('zero is a complete observed window only, and stale cutoff is dated even if generated later', () => {
  const zero=read({...valid,count:0,daily:valid.daily.map(r=>({...r,count:0}))})
  assert.equal(zero.count,0)
  assert.match(runMarkdown(zero),/\*\*0 observed runs\*\*/)
  assert.ok(!runGraph(zero).includes('NaN'))
  const stale=read({...valid,receipt_generated_at:'2026-12-28T11:00:00Z'},[producer],Date.parse('2026-12-28T12:00:00Z'))
  assert.equal(stale.stale,true)
  assert.match(runMarkdown(stale),/older receipt, not a current total/)
})
