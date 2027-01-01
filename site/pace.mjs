/* Public landing pace, from the same counted Git history and check receipts as the curve.
   Nothing from a running factory or a visitor's computer is in this chart. */
const QUARTER = 900, HALF = 1800, DAY = 86400, WEEK = 7 * DAY
const MAX_BARS = 720
const periods = [['24 hours', DAY], ['7 days', 7 * DAY], ['30 days', 30 * DAY], ['Project lifetime', null]]
const intervals = [['15 minutes', QUARTER], ['30 minutes', HALF], ['1 hour', 3600], ['1 day', DAY], ['1 week', WEEK]]
const whole = n => n.toLocaleString('en-US')
const utc = at => new Date(at * 1000).toISOString().slice(0, 16).replace('T', ' ') + ' UTC'
const align = (at, width) => Math.floor((at - (width === WEEK ? 4 * DAY : 0)) / width) * width + (width === WEEK ? 4 * DAY : 0)
const finite = n => Number.isSafeInteger(n) && n >= 0

/** Old or incomplete reports must not become made-up quarter-hours. */
export function paceModel(n) {
  const start = Date.parse(n.started_at) / 1000, end = Date.parse(n.read_at) / 1000
  const rows = n.pace?.rows
  if (!finite(start) || !finite(end) || start > end || n.pace?.bucket_seconds !== QUARTER ||
      !Array.isArray(rows) || !finite(n.changes) || !finite(n.verified)) return null
  let previous = -1, changes = 0, verified = 0
  for (const row of rows) {
    if (!Array.isArray(row) || row.length !== 3) return null
    const [at, all, checked] = row
    if (!finite(at) || at % QUARTER || at <= previous || at < align(start, QUARTER) || at > end ||
        !finite(all) || all === 0 || !finite(checked) || checked > all) return null
    previous = at
    changes += all; verified += checked
  }
  if (changes !== n.changes || verified !== n.verified) return null
  return { start, end, rows }
}

function bounds(model, period, width) {
  // Periods use the same current half-hour as the README, independent of zoom.
  // This preserves totals when changing intervals, including a partial first or last bar.
  const span = periods[period]?.[1]
  if (span === undefined || !intervals.some(([, value]) => width === value)) return null
  const start = Math.max(align(model.start, QUARTER), span === null ? 0 : align(model.end, HALF) + HALF - span)
  const first = align(start, width), last = align(model.end, width)
  return { start, first, count: Math.floor((last - first) / width) + 1 }
}

/** Keep every empty interval and refuse over-dense views instead of silently changing the interval. */
export function paceBins(model, period, width) {
  const b = bounds(model, period, width)
  if (!b || b.count < 1 || b.count > MAX_BARS) return null
  const bins = Array.from({ length: b.count }, (_, i) => {
    const begin = b.first + i * width, from = Math.max(begin, b.start, model.start), to = Math.min(begin + width, model.end)
    return { from, to, partial: from !== begin || to !== begin + width, all: 0, verified: 0 }
  })
  for (const [at, all, verified] of model.rows) {
    if (at < b.start) continue
    const bin = bins[Math.floor((at - b.first) / width)]
    if (bin) { bin.all += all; bin.verified += verified }
  }
  return bins
}

const say = b => `${b.from===b.to ? utc(b.to)+' (current interval)' : utc(b.from)+' to '+utc(b.to)+(b.partial?' (partial)':'')}: ${whole(b.verified)} verified of ${whole(b.all)} changes`
const label = (at, width) => new Date(at * 1000).toISOString().slice(width < DAY ? 5 : 0, width < DAY ? 16 : 10).replace('T', ' ')
const tall = n => Math.round(n * 100) / 100

/** A time-series with equal-width intervals, not a cumulative line. Every amount is in the table too. */
function graph(bins, interval) {
  const most = Math.max(1, ...bins.map(b => b.all)), left = Math.max(40, whole(most).length * 8 + 8)
  const width = Math.max(680, left + 14 + bins.length * 8), top = 16, bottom = 166, area = width - left - 12
  const pitch = area / bins.length
  const y = n => bottom - n / most * (bottom - top)
  const x = i => left + i * pitch + pitch / 2
  const ticks = [...new Set([0, Math.ceil(most / 2), most])]
  const gaps = Math.max(1, Math.min(bins.length - 1, 30, Math.floor(area / 155)))
  const dates = [...new Set(Array.from({length:gaps+1},(_,i)=>Math.round(i*(bins.length-1)/gaps)))]
  return `<div class="pace-scroll" tabindex="0" role="region" aria-label="Landing pace chart, scroll horizontally if needed">
<svg role="img" aria-label="Changes landing per interval, stacked by check evidence" viewBox="0 0 ${width} 194" width="${width}" height="194">
${ticks.map(n => `<line class="pace-grid" x1="${left}" x2="${width-12}" y1="${tall(y(n))}" y2="${tall(y(n))}"/><text x="3" y="${tall(y(n))}" dy="-4">${whole(n)}</text>`).join('')}
${bins.map((b,i) => {
    const w = Math.max(2, pitch * .72), bx = tall(x(i)-w/2)
    return `<g data-pace-index="${i}"><title>${say(b)}</title><rect class="pace-hit" x="${tall(x(i)-pitch/2)}" y="${top}" width="${tall(pitch)}" height="${bottom-top}"/>${b.all ? `<rect class="pace-unchecked" x="${bx}" width="${tall(w)}" y="${tall(y(b.all))}" height="${tall(bottom-y(b.all))}" rx="2"/>` : `<circle class="pace-idle" cx="${tall(x(i))}" cy="${bottom}" r="1.5"/>`}${b.verified ? `<rect class="pace-verified" x="${bx}" width="${tall(w)}" y="${tall(y(b.verified))}" height="${tall(bottom-y(b.verified))}" rx="2"/>` : ''}</g>`
  }).join('')}
${dates.map((i,j) => `<text x="${tall(j===0?left:j===dates.length-1?width-12:x(i))}" y="187" text-anchor="${j===0?'start':j===dates.length-1?'end':'middle'}">${label(bins[i].from, interval)}</text>`).join('')}
</svg></div>`
}

const options = (rows, selected, value) => rows.map((row, i) => `<option value="${value(row, i)}"${value(row,i)===selected?' selected':''}>${row[0]}</option>`).join('')
function chart(bins, interval) {
  const total = bins.reduce((n,b)=>n+b.all,0), checked = bins.reduce((n,b)=>n+b.verified,0)
  const active = bins.filter(b=>b.all).length
  return `<div class="pace-summary"><div><strong>${whole(total)}</strong><span>Landed changes</span></div><div><strong>${whole(checked)}</strong><span>Verified</span></div><div><strong>${whole(active)} <small>of ${bins.length}</small></strong><span>Active intervals</span></div></div>
<p class="pace-range">${utc(bins[0].from)} to ${utc(bins.at(-1).to)}. Edge intervals may be partial.</p>
${graph(bins,interval)}
<p class="pace-swipe" hidden>Scroll the chart to explore earlier intervals.</p>
<p class="pace-key"><span><i class="pace-verified"></i> Verified before landing</span><span><i class="pace-unchecked"></i> No qualifying check record</span></p>
<p class="pace-picked" aria-live="polite">${say(bins.at(-1))}</p>
<details class="pace-table"><summary>Exact counts by interval</summary><div class="scroll"><table><thead><tr><th scope="col">From (UTC)</th><th scope="col">To (UTC)</th><th scope="col">Changes</th><th scope="col">Verified</th></tr></thead><tbody>${bins.map(b=>`<tr><td>${utc(b.from)}</td><td>${utc(b.to)}${b.partial?' (partial)':''}</td><td>${b.all}</td><td>${b.verified}</td></tr>`).join('')}</tbody></table></div></details>`
}

export function pacePanel(n) {
  const model = paceModel(n)
  if (!model) return '<section class="pace"><h2>Landing pace</h2><div><p>This snapshot has no quarter-hour history. Finer intervals will appear with a new public count; the curve above is still available.</p></div></section>'
  const bins = paceBins(model, 0, HALF)
  return `<section class="pace" data-pace-panel>
    <div class="pace-head"><div><h2>Landing pace</h2><p>See the rhythm of changes reaching main, not just the total.</p></div>
    <div class="pace-controls" hidden><label>Period<select aria-label="Period">${options(periods,0,(_,i)=>i)}</select></label><label>Interval<select aria-label="Interval">${options(intervals,HALF,row=>row[1])}</select></label></div></div>
    <p class="small">Public Git history and saved check receipts. Receipt for this pace: <strong data-pace-count>${whole(n.verified)} of ${whole(n.changes)} verified</strong>, counted <time data-pace-at datetime="${new Date(model.end*1000).toISOString()}">${utc(model.end)}</time>. <a data-pace-source${typeof n.commit==='string'&&/^[a-f0-9]{40}$/.test(n.commit)?` href="https://github.com/ashlrai/spool/commit/${n.commit}">Main commit ${n.commit.slice(0,12)}`:' hidden>Source commit not recorded'}</a>.</p>
    <p class="small" data-latest-status>Showing the dated build receipt. The cumulative history and reproducible proof remain tied to the build snapshot.</p>
    <p class="pace-resolution" role="status" hidden>Choose a shorter period to see finer intervals.</p>
    <div class="pace-chart">${chart(bins, HALF)}</div>
    <div class="pace-data" hidden>${JSON.stringify(model)}</div>
  </section>`
}

function mount(panel) {
  let model = JSON.parse(panel.querySelector('.pace-data').textContent)
  const [period, interval] = panel.querySelectorAll('select'), chartEl = panel.querySelector('.pace-chart')
  const note = panel.querySelector('.pace-resolution')
  const sync = (keepReading = false) => {
    const oldTable = keepReading && chartEl.querySelector('.pace-table')
    const oldSummary = oldTable && oldTable.querySelector('summary')
    const restoreFocus = oldSummary && panel.ownerDocument.activeElement === oldSummary
    const tableOpen = oldTable?.open
    let step = Number(interval.value)
    for (const option of interval.options) {
      const range = bounds(model, Number(period.value), Number(option.value))
      option.disabled = !range || range.count > MAX_BARS
    }
    if (interval.selectedOptions[0].disabled) {
      const replacement = [...interval.options].find(o => !o.disabled && Number(o.value) >= step)
      if (!replacement) {
        note.hidden = false
        note.textContent = "This period is too long for the available intervals. Choose a shorter period."
        chartEl.textContent = ""
        return
      }
      interval.value = replacement.value
      note.hidden = false
      note.textContent = 'This period needs wider intervals. Choose a shorter period for finer detail.'
      step = Number(interval.value)
    } else note.hidden = true
    const bins = paceBins(model, Number(period.value), step)
    if (bins) {
      chartEl.innerHTML = chart(bins, step)
      if (tableOpen) chartEl.querySelector('.pace-table').open = true
      if (restoreFocus) chartEl.querySelector('.pace-table summary').focus({preventScroll:true})
      const scroll = chartEl.querySelector('.pace-scroll')
      scroll.scrollLeft = scroll.scrollWidth
      chartEl.querySelector('.pace-swipe').hidden = scroll.scrollWidth <= scroll.clientWidth
    }
  }
  // The dated build history above remains unchanged; only this pace panel updates.
  panel.addEventListener('spool:latest-count', event => {
    const receipt = event.detail?.receipt
    if (!receipt || receipt.repository !== 'ashlrai/spool' || receipt.branch !== 'main' || typeof receipt.commit!=='string' || !/^[a-f0-9]{40}$/.test(receipt.commit)) return
    const next = paceModel(receipt)
    if (!next || next.end <= model.end) return
    const date = panel.querySelector('[data-pace-at]'), count = panel.querySelector('[data-pace-count]'), source = panel.querySelector('[data-pace-source]')
    if (!date || !count || !source) return
    const before = model
    try {
      model = next
      sync(true)
      count.textContent = whole(receipt.verified) + ' of ' + whole(receipt.changes) + ' verified'
      date.textContent = utc(model.end); date.setAttribute('datetime', new Date(model.end*1000).toISOString())
      source.textContent = 'Main commit ' + receipt.commit.slice(0,12); source.setAttribute('href', 'https://github.com/ashlrai/spool/commit/' + receipt.commit); source.hidden = false
      event.detail.accepted = true
    } catch {
      model = before
      sync(true)
    }
  })
  period.addEventListener('change', () => sync())
  interval.addEventListener('change', () => sync())
  chartEl.addEventListener('pointerover', event => {
    const bar = event.target.closest?.('[data-pace-index]')
    if (bar) chartEl.querySelector('.pace-picked').textContent = bar.querySelector('title').textContent
  })
  chartEl.addEventListener('click', event => {
    const bar = event.target.closest?.('[data-pace-index]')
    if (bar) chartEl.querySelector('.pace-picked').textContent = bar.querySelector('title').textContent
  })
  sync()
  panel.querySelector('.pace-controls').hidden = false
  if (typeof ResizeObserver !== 'undefined') {
    // Changing the hint can change the observed panel's height. Apply the
    // write on the next frame, once, and only if the state actually changed.
    let frame = 0
    const observer = new ResizeObserver(() => {
      if (frame) return
      frame = requestAnimationFrame(() => {
        frame = 0
        const scroll = chartEl.querySelector('.pace-scroll'), hint = chartEl.querySelector('.pace-swipe')
        if (!scroll || !hint) return
        const hidden = scroll.scrollWidth <= scroll.clientWidth
        if (hint.hidden !== hidden) hint.hidden = hidden
      })
    })
    observer.observe(panel)
  }
}

if (typeof document !== 'undefined') for (const panel of document.querySelectorAll('[data-pace-panel]')) mount(panel)
