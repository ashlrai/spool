// A fixed night, independent of the homepage's newer counters. The hourly
// boundaries are the two cumulative columns of this receipt's history,
// December 23, 2026, 00:00 through 12:00 UTC. The pace rows agree.
const receipt = 'https://github.com/ashlrai/spool/blob/8a207767daf3aef9b9e6c990b1b7d9fe543beb8f'
const history = [
  [892, 843], [1011, 961], [1133, 1083], [1180, 1130], [1287, 1236],
  [1394, 1309], [1511, 1403], [1795, 1685], [1903, 1788], [1956, 1838],
  [2052, 1933], [2336, 2216], [2387, 2266],
]
const hours = history.slice(1).map(([, count], i) => count - history[i][1])
// Among the verified commits in each hour, those bearing "Spool-Job: ".
// Apply the same filter as adapters/public_numbers.py to the non-merge
// commits introduced by each checked pull request in verified.tsv.
const marked = [113, 115, 28, 78, 0, 0, 172, 0, 0, 0, 172, 0]
const difference = i => (history.at(-1)[i] - history[0][i]).toLocaleString('en-US')

// Eight dots to a row. One short dashed stroke per row keeps 1,423 dots
// out of the page's DOM. The counts sit above the last partial row.
export function overnight() {
  const columns = hours.map((count, i) => {
    const x = 60 * i + 30, rows = Math.ceil(count / 8)
    const dots = (first, end, color) => {
      let path = ''
      while (first < end) {
        const left = first % 8, size = Math.min(8 - left, end - first)
        path += `M${x - 21 + 6 * left} ${250 - 6 * Math.floor(first / 8)}h${size * 6 - 3}`
        first += size
      }
      return path && `<path d="${path}" stroke="${color}" stroke-linecap="round" stroke-width="4.6" stroke-dasharray="0 6"/>`
    }
    return `<g><text x="${x}" y="${244 - 6 * rows}">${count}</text>${dots(0, marked[i], 'white')}${dots(marked[i], count, '#a2afff')}</g>`
  })
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 720 304" fill="white" font-family="system-ui,sans-serif" font-size="27" font-weight="600" text-anchor="middle">
${columns.join('\n')}
<path stroke="#a2afff" stroke-width="2" d="M2 264H718M2 263v10M180 263v10M360 263v10M540 263v10M718 263v10"/>
<g font-weight="400" fill="#e0e4ff"><text x="0" y="299" text-anchor="start">7 PM</text><text x="180" y="299">10 PM</text><text x="360" y="299">1 AM</text><text x="540" y="299">4 AM</text><text x="720" y="299" text-anchor="end">7 AM</text></g>
</svg>`
  return {
    svg, receipt, landed: difference(0), verified: difference(1), hours: hours.join(', '),
    marked: marked.reduce((sum, n) => sum + n), markedHours: marked.join(', '),
  }
}
