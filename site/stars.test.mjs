import test from 'node:test'
import assert from 'node:assert/strict'
import {starSeries,starChart} from './numbers.mjs'

const at='2026-12-27T17:50:00Z'
const rows=[['2026-12-22T10:00:00Z',10],['2026-12-25T12:00:00Z',7],[at,8]]
const fixture={stars:8,read_at:at,star_history:{kind:'observed_github_counts',count:8,observed_at:at,rows}}
test('observed history permits unstars, gaps and a count under ten',()=>{
  assert.deepEqual(starSeries(fixture),fixture.star_history)
  const html=starChart(fixture)
  assert.match(html,/8 GitHub stars observed December 27, 2026 at 17:50 UTC/)
  assert.match(html,/M0\.00 0\.00L[0-9.]+ 30\.00L100\.00 20\.00/)
  assert.match(html,/Missing days are not measured/)
  assert.match(html,/Observed star counts/)
  assert.match(html,/December 25, 2026 at 12:00 UTC/)
})
test('legacy, conflicting, future-invalid shape and duplicate date do not draw estimated totals',()=>{
  assert.equal(starChart({stars:12,history:{rows:[[at,1,1,12]]}}),'')
  for(const change of [
    {count:7},{observed_at:'bad'},{observed_at:'2026-12-28T00:00:00Z',rows:[['2026-12-28T00:00:00Z',8]]},{rows:[[at,7]]},{rows:[[at,8],[at,8]]},
    {rows:[['2026-02-30T00:00:00Z',1],[at,8]]},{rows:[[at,true]]},{rows:[[at,'8']]},
  ]){
    assert.equal(starChart({...fixture,star_history:{...fixture.star_history,...change}}),'')
  }
})
test('only one observation is not a fabricated curve; real zero is shown',()=>{
  const html=starChart({stars:0,read_at:at,star_history:{kind:'observed_github_counts',count:0,observed_at:at,rows:[[at,0]]}})
  assert.match(html,/0 GitHub stars observed/)
  assert.doesNotMatch(html,/<svg/)
  assert.match(html,/<td>0<\/td>/)
})
