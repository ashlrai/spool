// Use the public numbers receipt, never a guessed count. A newer history receipt
// can date the same count more precisely; older builds still say when they counted.
function moment(value) {
  if (typeof value !== 'string' || !/^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d{3})?Z$/.test(value)) return null
  const date = new Date(value)
  const exact = value.includes('.') ? value : value.slice(0, -1) + '.000Z'
  if (!Number.isFinite(+date) || date.toISOString() !== exact) return null
  return value
}

export function starSnapshot(numbers) {
  if (numbers?.repository !== 'ashlrai/spool' || !Number.isSafeInteger(numbers.stars) || numbers.stars < 0) return null
  const history = numbers.star_history
  const at = history?.kind === 'observed_github_counts' && history.count === numbers.stars && moment(history.observed_at)
  return moment(at || numbers.read_at) ? { count: numbers.stars, at: at || numbers.read_at } : null
}
