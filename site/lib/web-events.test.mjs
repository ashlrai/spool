import test from 'node:test'
import assert from 'node:assert/strict'
import {websiteEvents} from './web-events.mjs'
const encoder = new TextEncoder()
const bytes = row => encoder.encode(JSON.stringify(row))
const allowed = {consent: true, dnt: false, gpc: false}
const ordinary = [1, 'page_group', 'home', 'mac', 'unknown', 'github']
const download = [1, 'download_cta', 'download', 'mac', 'v1.2.3', 'direct']
const day = Date.UTC(2028, 0, 1)
const fixture = options => websiteEvents({enabled: true, releases: ['v1.2.3'], clock: () => day, ...options})
function conserved(s) {
  assert.equal(s.accepted, s.counts.reduce((sum, row) => sum + row.count, 0))
  assert.equal(s.attempts, s.accepted + Object.values(s.rejected).reduce((a, b) => a + b, 0))
}

test('default off, consent required, missing or positive privacy signals take precedence', () => {
  const off = websiteEvents()
  assert.equal(off.record(bytes(ordinary), allowed), 'not_collected')
  assert.equal(off.snapshot().attempts, 0)
  for (const privacy of [null, {}, {...allowed, consent: false}, {...allowed, consent: 'true'}, {...allowed, dnt: true}, {...allowed, gpc: true}, {...allowed, dnt: undefined}, {...allowed, gpc: undefined}]) {
    const store = fixture()
    assert.equal(store.record(bytes(ordinary), privacy), 'not_collected')
    assert.equal(store.snapshot().day, null)
    assert.equal(store.snapshot().attempts, 0)
    conserved(store.snapshot())
  }
})

test('records only exact public event dimensions; repeats are events not unique users', () => {
  const store = fixture()
  for (const row of [ordinary, ordinary, download]) assert.equal(store.record(bytes(row), allowed), 'counted')
  assert.deepEqual(store.snapshot(), {day: '2028-01-01', attempts: 3, accepted: 3, rejected: {body: 0, schema: 0, capacity: 0}, counts: [
    {dimensions: ordinary.slice(1), count: 2}, {dimensions: download.slice(1), count: 1},
  ]})
  const snapshot = store.snapshot()
  snapshot.counts[0].dimensions[0] = 'tampered'
  snapshot.rejected.body = 99
  assert.equal(store.snapshot().counts[0].dimensions[0], 'page_group')
  conserved(store.snapshot())
})

test('bounded strict bytes and schema reject rather than retain arbitrary data', () => {
  const store = fixture()
  const malformed = [null, new Uint8Array(), new Uint8Array(257), new Uint8Array([255]), encoder.encode('{broken')]
  for (const value of malformed) assert.equal(store.record(value, allowed), 'body')
  const invalid = [null, {}, [...ordinary, 'visitor-id'], [2, ...ordinary.slice(1)], [1, 'activation', 'home', 'mac', 'unknown', 'github'],
    [1, 'page_group', 'https://example.invalid/?private=secret', 'mac', 'unknown', 'github'],
    [1, 'page_group', 'home', 'serial', 'unknown', 'github'], [1, 'page_group', 'home', 'mac', 'v1.2.3', 'github'],
    [1, 'download_cta', 'numbers', 'mac', 'v1.2.3', 'github'], [1, 'download_cta', 'download', 'mac', 'v1.2.4', 'github'],
    [1, 'download_cta', 'download', 'mac', 'v1.2.3', 'https://example.invalid/private'],
    [1, 'page_group', 'home', 'mac', 'unknown', {referrer: 'private'}]]
  for (const row of invalid) assert.equal(store.record(bytes(row), allowed), 'schema')
  assert.throws(() => fixture({releases: ['v1.2.3', 'v1.2.4', 'v1.2.5', 'v1.2.6']}))
  assert.throws(() => fixture({releases: ['arbitrary']}))
  assert.throws(() => fixture({releases: ['v1.2.3\n']}))
  assert.throws(() => fixture({releases: ['v1.2.3', 'v1.2.3']}))
  const s = store.snapshot()
  assert.deepEqual(s.rejected, {body: malformed.length, schema: invalid.length, capacity: 0})
  assert.deepEqual(s.counts, [])
  for (const privateValue of ['visitor-id', 'secret', 'serial', 'referrer', 'example.invalid']) assert.ok(!JSON.stringify(s).includes(privateValue))
  conserved(s)
})

test('exhaustive daily dimensions yield only 630 cells with three releases', () => {
  const store = fixture({releases: ['v1.2.3', 'v1.2.2', 'v1.2.1']})
  for (const page of ['home', 'docs', 'download', 'pricing', 'numbers'])
    for (const platform of ['mac', 'windows', 'linux', 'other', 'unknown'])
      for (const source of ['direct', 'github', 'search', 'social', 'other', 'unknown']) {
        assert.equal(store.record(bytes([1, 'page_group', page, platform, 'unknown', source]), allowed), 'counted')
        if (page !== 'numbers') for (const release of ['unknown', 'v1.2.3', 'v1.2.2', 'v1.2.1'])
          assert.equal(store.record(bytes([1, 'download_cta', page, platform, release, source]), allowed), 'counted')
      }
  assert.equal(store.snapshot().counts.length, 630)
  assert.ok(store.snapshot().counts.every(row => row.count === 1))
  conserved(store.snapshot())
})

test('minute bound, day turnover, clock regression and unavailable clock preserve conservation', () => {
  assert.equal(fixture({clock: () => { throw Error('clock') }}).record(bytes(ordinary), allowed), 'clock_unavailable')
  let time = day
  const store = fixture({clock: () => time})
  for (let i = 0; i < 1200; i++) assert.equal(store.record(bytes(ordinary), allowed), 'counted')
  assert.equal(store.record(bytes(ordinary), allowed), 'rate_limited')
  assert.equal(store.snapshot().attempts, 1200)
  time += 60_000
  assert.equal(store.record(bytes({}), allowed), 'schema')
  const previous = store.snapshot()
  time -= 1
  assert.equal(store.record(bytes(ordinary), allowed), 'clock_unavailable')
  time = NaN
  assert.equal(store.record(bytes(ordinary), allowed), 'clock_unavailable')
  assert.deepEqual(store.snapshot(), previous)
  conserved(previous)
  time = day + 86_400_000
  assert.equal(store.record(bytes(download), allowed), 'counted')
  assert.deepEqual(store.snapshot(), {day: '2028-01-02', attempts: 1, accepted: 1, rejected: {body: 0, schema: 0, capacity: 0}, counts: [{dimensions: download.slice(1), count: 1}]})
  conserved(store.snapshot())
})
