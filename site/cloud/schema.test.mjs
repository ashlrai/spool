import test from 'node:test'
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {dirname, join} from 'node:path'
import {fileURLToPath} from 'node:url'

const sql = readFileSync(join(dirname(fileURLToPath(import.meta.url)), 'schema.sql'), 'utf8')
const tables = ['users', 'sessions', 'entitlements', 'devices', 'factories', 'leases', 'meters', 'grants']

function block(name) {
  const start = sql.search(new RegExp(`create table ${name}\\b`, 'i'))
  assert.notEqual(start, -1, `schema names ${name}`)
  const rest = sql.slice(start)
  const end = rest.search(/;\s*(?:create table|alter table|$)/i)
  return rest.slice(0, end === -1 ? rest.length : end)
}

test('schema names every table the cloud contract needs', () => {
  for (const name of tables) block(name)
})

test('every table is keyed by user id and has row security', () => {
  for (const name of tables) {
    const body = block(name)
    assert.match(body, /\buser_id\b/, `${name} lacks user_id`)
    const secured = new RegExp(`alter table ${name}\\s+enable row level security`, 'i')
    assert.match(sql, secured, `${name} lacks row security`)
  }
})
