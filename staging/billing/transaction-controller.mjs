/** Private source prototype for a dedicated transaction connection. No store or
 * route calls this. The opener is a trusted internal protocol adapter, never
 * provided by the requester. No retries or unknown-outcome replay. */
class TransactionFailure extends Error {
  constructor(code, cause) {
    super('transaction unavailable')
    this.code = code
    if (typeof cause?.code === 'string' && /^[0-9A-Z]{5}$/.test(cause.code)) this.sqlstate = cause.code
  }
}
const failure = (code, cause) => new TransactionFailure(code, cause)
const confirmed = (reply, command, state) => reply?.command === command && reply?.state === state

// This is an accidental control-statement fence for trusted static reducer
// SQL, not a SQL allowlist for untrusted callers. PostgreSQL extended query
// still binds all values and rejects multiple statements in a prepared query.
const statement = sql => typeof sql === 'string' && !sql.includes('\0') &&
  /^(SELECT|INSERT|UPDATE|DELETE|WITH)\b/i.test(sql.trim())
const savepoint = sql => typeof sql === 'string' &&
  /^(?:SAVEPOINT|ROLLBACK TO SAVEPOINT|RELEASE SAVEPOINT) [a-z_][a-z0-9_]{0,62}$/i.test(sql.trim())

export function privateTransactions(open, {limit = 8000} = {}) {
  if (!Number.isSafeInteger(limit) || limit <= 0) throw new TypeError('invalid transaction deadline')
  return {
    async transaction(callback) {
      if (typeof callback !== 'function') throw new TypeError('invalid transaction callback')
      let line, stage = 'opening', cancelled = false, accepting = false, failed = false, firstError, lastState = null, timer
      let tail = Promise.resolve()
      const close = () => {
        if (!cancelled) cancelled = true
        accepting = false
        line?.end()
      }
      const fence = () => {
        if (cancelled) throw failure('transaction_unconfirmed')
      }
      const raw = async (sql, params = []) => {
        fence()
        return line.result(sql, params)
      }
      const remember = error => { if (!failed) { failed = true; firstError = error } }
      const submit = (sql, params, allowed) => {
        if (!accepting || cancelled) return Promise.reject(failure('transaction_closed'))
        const bound = Array.isArray(params) ? params.slice() : null
        const work = tail.then(async () => {
          fence()
          if (failed) throw firstError
          if (!allowed || !bound || bound.length > 32767 || bound.some(value => value !== null && !['string','number','boolean'].includes(typeof value) || typeof value === 'number' && !Number.isFinite(value))) throw failure('transaction_statement_refused')
          let reply
          try { reply = await raw(sql, bound) }
          catch (error) { lastState = error?.transactionState ?? null; throw error }
          lastState = reply.state
          if (lastState !== 'T' || typeof reply.command !== 'string' || !reply.command) throw failure('transaction_unconfirmed')
          return {rows: reply.rows, fields: reply.fields}
        })
        tail = work.catch(remember)
        return work
      }
      const session = Object.freeze({
        query: (sql, params = []) => submit(sql, params, statement(sql)),
        exec: sql => submit(sql, [], savepoint(sql)),
      })
      const work = (async () => {
        line = await open()
        // An open can arrive after the deadline. Dispose without sending BEGIN.
        if (cancelled) { line.end(); fence() }
        line.hold(true)
        stage = 'beginning'
        if (!confirmed(await raw('BEGIN ISOLATION LEVEL READ COMMITTED'), 'BEGIN', 'T'))
          throw failure('transaction_unconfirmed')
        stage = 'work'
        lastState = 'T'
        accepting = true
        let result
        try { result = await callback(session) }
        catch (error) { remember(error) }
        finally { accepting = false }
        // A callback may have queued a statement without awaiting it.
        await tail
        fence()
        if (failed) {
          if (lastState !== 'T' && lastState !== 'E') throw failure('transaction_unconfirmed', firstError)
          stage = 'rollback'
          let reply
          try { reply = await raw('ROLLBACK') }
          catch { throw failure('transaction_unconfirmed', firstError) }
          if (!confirmed(reply, 'ROLLBACK', 'I')) throw failure('transaction_unconfirmed', firstError)
          stage = 'done'
          throw failure('transaction_rolled_back', firstError)
        }
        stage = 'commit'
        let reply
        try { reply = await raw('COMMIT') }
        catch { throw failure('commit_unknown') }
        if (confirmed(reply, 'ROLLBACK', 'I')) {
          stage = 'done'
          throw failure('transaction_rolled_back')
        }
        // A ReadyForQuery alone, an ErrorResponse, or a lost line never proves commit.
        if (!confirmed(reply, 'COMMIT', 'I')) throw failure('commit_unknown')
        stage = 'done'
        return result
      })()
      const deadline = new Promise((_, reject) => {
        timer = setTimeout(() => {
          const code = stage === 'commit' ? 'commit_unknown' : stage === 'opening' ? 'transaction_not_started' : 'transaction_unconfirmed'
          close()
          reject(failure(code))
        }, limit)
      })
      try { return await Promise.race([work, deadline]) }
      catch (error) {
        if (error instanceof TransactionFailure) throw error
        throw failure(stage === 'opening' ? 'transaction_not_started' :
          stage === 'commit' ? 'commit_unknown' : 'transaction_unconfirmed', error)
      } finally {
        clearTimeout(timer)
        close() // Fresh line per transaction, even after success. Never reuse state.
      }
    },
  }
}
