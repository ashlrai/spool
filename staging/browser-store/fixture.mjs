/** Synthetic, in-process SQL only. These catalog rows cannot prove real PostgreSQL privileges. */
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { DatabaseSync } from 'node:sqlite'
import { fixture, first, origin } from '../fixture.mjs'
import { previewStore } from './postgres.mjs'

export const scope = { projectId: 'synthetic-project', origin, githubId: '42', until: first + 90 }
export const invitationId = 'a'.repeat(32)
export const owner = { github_id: '42', user_id: 'usr_' + 'u'.repeat(22), login: 'invited', name: 'Example' }
export const token = { session_hash: 'c'.repeat(64), user_id: owner.user_id, expires_at: first + 60 }
export const state = { state: 's'.repeat(22), verifier: 'v'.repeat(43), next: '/account', expires_at: first + 60 }

export function rig(t) {
  const f = fixture(), db = new DatabaseSync(':memory:')
  t.after(() => db.close())
  db.exec(`PRAGMA foreign_keys = ON;
    ATTACH ':memory:' AS spool_browser;
    ATTACH ':memory:' AS pg_catalog;
    CREATE TABLE pg_catalog.pg_roles(oid, rolname, current_user, session_user, rolcanlogin, rolinherit,
      rolsuper, rolcreaterole, rolcreatedb, rolreplication, rolbypassrls);
    INSERT INTO pg_catalog.pg_roles VALUES (7,'spool_preview_browser','spool_preview_browser','spool_preview_browser',1,0,0,0,0,0,0);
    CREATE TABLE pg_catalog.pg_auth_members(member);
    CREATE TABLE pg_catalog.pg_shdepend(refclassid, refobjid, deptype);
    CREATE TABLE pg_catalog.pg_namespace(oid);
    INSERT INTO pg_catalog.pg_namespace VALUES (9);`)
  const ddl = readFileSync(new URL('./contract.sql', import.meta.url), 'utf8')
  db.exec(ddl.replaceAll('REFERENCES spool_browser.', 'REFERENCES '))
  db.prepare(`INSERT INTO spool_browser.invitation (invitation_id,project_id,origin,github_id,until_at)
    VALUES (?,?,?,?,?)`).run(invitationId, scope.projectId, scope.origin, scope.githubId, scope.until)
  const statements = [], rights = new Set(), time = { ms: f.clock.ms }
  db.function('db_seconds', () => Math.floor(time.ms / 1000))
  db.function('current_database', () => 'synthetic')
  const relation = db.prepare("SELECT 1 FROM spool_browser.sqlite_schema WHERE name=? AND type='table'")
  for (const name of ['database', 'schema', 'table', 'any_column']) {
    db.function('has_' + name + '_privilege', (target, privilege) => {
      if (name === 'table' && privilege === 'SELECT') return Number(!!relation.get(target.split('.')[1]))
      return Number(rights.has(name))
    })
  }
  async function query(text, params) {
    statements.push({ text, params })
    assert.doesNotMatch(text, /;|\b(?:CREATE\s+TABLE|ALTER|GRANT|REVOKE|TRUNCATE\s+TABLE|DROP|SET\s+ROLE|EXECUTE)\b/i)
    // SQLite takes numbered names as a map and lacks PostgreSQL's catalog casts and clock.
    const sql = text.replaceAll("'pg_catalog.pg_authid'::regclass", "'pg_catalog.pg_authid'")
      .replaceAll('floor(extract(epoch from pg_catalog.statement_timestamp()))', 'db_seconds()')
      .replaceAll('pg_catalog.has_', 'has_').replaceAll('pg_catalog.current_database()', 'current_database()')
    const rows = db.prepare(sql).all(Object.fromEntries(params.map((x, i) => [i + 1, x])))
    for (const row of rows) if (Object.hasOwn(row, 'expires_at')) row.expires_at = String(row.expires_at)
    return rows
  }
  const options = { enabled: true, scope: { ...scope }, invitationId, query, now: f.options.now }
  const store = previewStore(options)
  f.options.store = store
  return { ...f, server: f.options, store, db, time, options, statements, rights, query }
}
