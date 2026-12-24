import assert from 'node:assert/strict'
import { test } from 'node:test'
import { paceModel, paceBins, pacePanel } from './pace.mjs'

const start = Date.parse('2026-01-01T00:00:00Z') / 1000
const now = start + 2*86400 + 300
const stamp = at => new Date(at*1000).toISOString()
const rows = [[start, 3, 1], [start + 900, 2, 2], [now - 3900, 4, 2], [now - 300, 1, 0]]
const report = {started_at:stamp(start), read_at:stamp(now), changes:10, verified:5, pace:{bucket_seconds:900, rows}}

test('the receipt is exact, and old or invalid data is not fabricated', () => {
  assert.deepEqual(paceModel(report), {start,end:now,rows})
  for (const bad of [
    {...report,pace:null}, {...report,verified:6}, {...report,changes:11},
    {...report,pace:{bucket_seconds:1800,rows}}, {...report,pace:{bucket_seconds:900,rows:[rows[1],rows[0],...rows.slice(2)]}},
    {...report,pace:{bucket_seconds:900,rows:[...rows,[now+900,1,1]]}},
    {...report,pace:{bucket_seconds:900,rows:[[start,3,4],...rows.slice(1)]}},
    {...report,pace:{bucket_seconds:900,rows:[[start+1,3,1],...rows.slice(1)]}},
  ]) assert.equal(paceModel(bad),null)
  assert.match(pacePanel({...report,pace:undefined}), /no quarter-hour history/)
  assert.doesNotMatch(pacePanel({...report,pace:undefined}), /data-pace-panel/)
})

test('fine and coarse bins preserve exact period totals, empty intervals and partial edges', () => {
  const model=paceModel(report), totals = bins => [bins.reduce((n,b)=>n+b.all,0),bins.reduce((n,b)=>n+b.verified,0)]
  for (const interval of [900,1800,3600,86400,604800]) {
    const recent=paceBins(model,0,interval), life=paceBins(model,3,interval)
    assert.deepEqual(totals(recent),[5,2])
    assert.deepEqual(totals(life),[10,5])
    assert.equal(recent.at(-1).to,now)
    assert.equal(recent.at(-1).partial,true)
  }
  const half=paceBins(model,0,1800)
  assert.equal(half.length,48)
  assert.equal(half.at(-1).all,1)
  assert.equal(half.at(-2).all,0)
  assert.equal(half.at(-3).all,4)
  assert.equal(half.at(-3).verified,2)
  assert.equal(half.filter(b=>b.all===0).length,46)
  assert.equal(paceBins(model,0,600),null)
  assert.equal(paceBins(model,99,900),null)
})
test('bounded views never silently coarsen and retain totals on older projects', () => {
  const old={...report,started_at:stamp(start-900*86400)}, model=paceModel(old)
  assert.equal(paceBins(model,3,900),null)
  assert.equal(paceBins(model,3,86400),null)
  const bins=paceBins(model,3,604800)
  assert.ok(bins.length<720)
  assert.equal(bins.reduce((n,b)=>n+b.all,0),10)
})
test('the initial static panel has the chart, UTC timestamp, and exact table', () => {
  const html=pacePanel(report)
  assert.match(html,/Landing pace/)
  assert.match(html,/Verified before landing/)
  assert.match(html,/No qualifying check record/)
  assert.match(html,/snapshot was counted at 2026-01-03 00:05 UTC/)
  assert.equal((html.match(/data-pace-index="/g)||[]).length,48)
  assert.match(html,/Exact counts by interval/)
  assert.match(html,/class="pace-controls" hidden/)
  assert.match(html,/class="pace-data" hidden/)
})
