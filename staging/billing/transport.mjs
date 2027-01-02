// Private adapter for the dedicated controller, not a production connector.
// No URL, open, reconnect, or network capability is supplied by this module.
import { transactionProjection } from './projection.mjs'

function result(reply, numeric) {
  if (!Array.isArray(reply?.fields) || !Array.isArray(reply.rows)) throw new Error('fixture SQL shape')
  const fields = reply.fields
  const seen = new Set()
  for (const {name,dataTypeID} of fields) {
    if (typeof name!=='string' || seen.has(name) || !Number.isSafeInteger(dataTypeID)) throw new Error('fixture SQL shape')
    seen.add(name)
  }
  return {fields,rows:reply.rows.map(row=>{
    const converted={...row}
    for(const {name,dataTypeID} of fields) if (dataTypeID===20 && row[name]!=null) {
      const raw=String(row[name])
      if (!/^-?(0|[1-9][0-9]*)$/.test(raw) || !Number.isSafeInteger(Number(raw))) throw new Error('fixture bigint outside exact range')
      converted[name]=numeric?Number(raw):raw
    }
    return converted
  })}
}
export function bindFixtureTransport(readRows, transactions) {
  const root = {
    query:async (sql,args=[])=>({rows:await readRows(sql,args)}),
    transaction:fn=>transactions.transaction(tx=>fn(Object.freeze({
      query:async (sql,args=[])=>result(await tx.query(sql,args),true),
      exec:sql=>tx.exec(sql),
    }))),
  }
  // The native-tested reducer reads int8 as exact numbers; the existing store
  // expects its established Postgres bigint representation. All store SQL
  // executes through the same transaction's query, never the ordinary queue.
  const storeFor=db=>transactionProjection(async(sql,args=[])=>{
    const reply=await db.query(sql,args)
    return reply.fields ? result(reply,false).rows : reply.rows
  })
  return {db:root,storeFor}
}
