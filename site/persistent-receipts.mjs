import { parse, plain } from '../desktop/src/markdown.mjs'

// Only links in the guide's contribution column count. If the guide or agent
// table changes shape, fail the build instead of publishing a guessed count.
export function persistentReceipts(source, names, repo) {
  const header = ['Agent', 'What it needs once', 'A change of it that is part of Spool']
  const tables = parse(source).filter(block => block.type === 'table' && block.rows[0]?.length === header.length && header.every((text, i) => plain(block.rows[0][i]) === text))
  if (tables.length !== 1) throw new Error('Expected one persistent-agent contribution table')
  const known = new Set(names), seen = new Set(), receipts = new Set()
  for (const row of tables[0].rows.slice(1)) {
    const name = plain(row[0] ?? [])
    if (row.length !== 3 || !known.has(name) || seen.has(name)) throw new Error(`Unexpected persistent-agent row: ${name}`)
    seen.add(name)
    const cell = row[2]
    if (!cell.length) continue
    const link = cell[0]
    if (cell.length !== 1 || link.type !== 'link' || !link.to.startsWith(`${repo}/`) || !/^(?:pull\/[1-9]\d*|commit\/[a-f0-9]{40})$/.test(link.to.slice(repo.length + 1))) throw new Error(`Expected a Spool contribution link for ${name}`)
    receipts.add(name)
  }
  if (seen.size !== known.size || known.size !== names.length) throw new Error('Persistent-agent contribution rows do not match the agent table')
  return receipts
}
