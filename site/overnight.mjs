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

// Distinct checked pull requests by merge hour in verified.tsv, lines 49–348.
// The interval ends before 12:00 UTC. PRs and commits use different units.
const prs = [6, 9, 9, 13, 30, 36, 46, 35, 34, 30, 30, 22]
const labels = ['7 PM','8 PM','9 PM','10 PM','11 PM','12 AM','1 AM','2 AM','3 AM','4 AM','5 AM','6 AM']

// Six columns per row leave room for both counts on a small phone.
// Eight dots to a row keep all 1,423 verified commits out of the page DOM.
export function overnight(backdrop = false) {
  const columns = hours.map((count, i) => {
    const x = 120 * (i % 6) + 60, y = i < 6 ? 168 : 559, rows = Math.ceil(count / 8)
    const dots = (first, end, color) => {
      let path = ''
      while (first < end) {
        const left = first % 8, size = Math.min(8 - left, end - first)
        path += `M${x - 21 + 6 * left} ${y - 6 * Math.floor(first / 8)}h${size * 6 - 3}`
        first += size
      }
      return path && `<path d="${path}" stroke="${color}" stroke-linecap="round" stroke-width="4.6" stroke-dasharray="0 6"/>`
    }
    return `<g><text x="${x}" y="${y - 6 * rows - 5}">${count}</text>${dots(0, marked[i], 'white')}${dots(marked[i], count, '#a2afff')}<rect x="${x - prs[i]}" y="${y + 16}" width="${2 * prs[i]}" height="8" rx="4" fill="#7be2cc"/><text x="${x}" y="${y + 52}" fill="#bdf8ec">${prs[i]}</text><text x="${x}" y="${y + 87}" fill="#e0e4ff" font-size="28" font-weight="400">${labels[i]}</text></g>`
  })
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="720" height="665" viewBox="0 0 720 665" fill="white" font-family="system-ui,sans-serif" font-size="32" font-weight="600" text-anchor="middle">
<title>1,423 checked commits and 300 checked pull requests, December 22–23, 2026, EST</title>
${backdrop ? '<rect width="720" height="665" rx="20" fill="#3f4bd1"/>' : ''}
<g font-size="28"><text x="360" y="30">7 PM–1 AM EST</text><text x="360" y="304">1 AM–7 AM EST</text></g>
${columns.join('\n')}
</svg>`
  return {
    svg, receipt, landed: difference(0), verified: difference(1), hours: hours.join(', '),
    marked: marked.reduce((sum, n) => sum + n), markedHours: marked.join(', '),
    prs: prs.reduce((sum, n) => sum + n, 0), prHours: prs.join(', '),
  }
}
