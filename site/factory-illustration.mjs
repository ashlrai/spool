/* desktop/tests/site-pictures.spec.ts records the actual Home loop of one
   example factory. Keep its product marks in their native seats, including
   the three separately reported teammates. */
const safe = text => text.replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c])

export function factoryIllustration({ front, back, seats, beads, rings }) {
  const marks = [...new Set([...beads, ...rings].map(item => item.mark))]
  const placed = b => Number.isInteger(b.seat) && b.seat >= 0 && b.seat < seats &&
    Number.isFinite(b.x) && Number.isFinite(b.y) && Number.isInteger(b.count) &&
    (b.report ? b.count === 0 : b.count > 1 && b.count < 10)
  const readable = r => [1, 2].includes(r.left.length) &&
    r.left.every(n => n === null || Number.isFinite(n) && n >= 0 && n <= 100)
  if (!Number.isInteger(seats) || seats < 1 || marks.some(id => !/^[a-z0-9-]+$/.test(id)) ||
      !beads.length || !beads.every(placed) || new Set(beads.map(b => b.seat)).size !== beads.length ||
      !rings.length || !rings.every(readable)) {
    throw new Error('Review the example factory capture before building')
  }
  // The same SVG files as the desktop, lazy-loaded like the other site images.
  // The SVG viewport keeps each image attached to its seat at any screen width.
  const icon = (item, x, y, size) => {
    const image = `<foreignObject x="${x}" y="${y}" width="${size}" height="${size}">` +
      `<img src="/marks/${item.mark}.svg" alt="" loading="lazy"></foreignObject>`
    // Apply the ink to the SVG group. A filter on the nested HTML image
    // can hide a decoded mark in transformed groups in WebKit.
    return item.mono ? `<g class="factory-mono" filter="url(#factory-ink)">${image}</g>` : image
  }
  const total = beads.reduce((sum, b) => sum + b.count, 0)
  // Leave a fraction of a unit at the crossing for SVG path interpolation.
  const bead = b => {
    const content = b.report ? icon(b, -5.7, -5.7, 11.4) : icon(b, -7.3, -4.4, 8.8) +
      `<text x="4.6" y="2.55" text-anchor="middle" font-size="7" font-weight="600">${b.count}</text>`
    return `<g class="factory-bead${b.report ? ' factory-report' : ''}" data-phase="${b.seat / seats}" transform="translate(${b.x} ${b.y})">` +
      `<title>${safe(b.label)}</title><circle r="${b.report ? 8.9 : 9.4}"/>${content}</g>`
  }
  const thread = (radius, left) => {
    const shape = `cx="18" cy="18" r="${radius}"`
    if (left === null) return `<circle ${shape} class="factory-unread"/>`
    return `<circle ${shape} class="factory-ring-track"/>${left ? `<circle ${shape} class="factory-ring-value" pathLength="100" stroke-dasharray="${left} 100" transform="rotate(-90 18 18)"/>` : ''}`
  }
  const ring = r => {
    const title = safe(r.label)
    const detail = 'Demo sidebar. ' + safe(r.label.replace(/, ready|, (?:resets|ends) in [^,]+/g, '').replace(' subscription', '') + (r.left[0] === null ? ', no limit set' : ''))
    const arcs = r.left.map((left, i) => thread(r.left.length === 1 ? 16 : i ? 14 : 17, left)).join('')
    return `<details name="factory-resource"><summary aria-label="${title}" data-tip="${detail}">` +
      `<svg viewBox="0 0 36 36" aria-hidden="true">${arcs}<g${r.resting ? ' opacity=".45"' : ''}>${icon(r, 9.5, 9.5, 17)}</g></svg>` +
      `</summary><span class="factory-detail">${detail}</span></details>`
  }
  const figure = `<figure class="drawn factory-illustration" aria-label="Example factory in Spool">
  <svg class="factory-loop" viewBox="190 50 198 104" role="img" aria-label="${safe(beads.map(b => b.label).join('. '))}">
    <defs>
      <filter id="factory-ink"><feFlood/><feComposite in2="SourceAlpha" operator="in"/></filter>
      <mask id="factory-crossing" maskUnits="userSpaceOnUse" x="190" y="50" width="198" height="104"><path fill="#fff" d="M190 50h198v104H190Z"/><path d="${safe(front)}" fill="none" stroke="#000" stroke-width="35"/></mask>
    </defs>
    <path class="factory-rear" d="${safe(back)}" mask="url(#factory-crossing)" fill="none" stroke-width="26"/>
    <path class="factory-front" d="${safe(front)}" fill="none" stroke-width="26"/>
    ${beads.map(bead).join('')}
  </svg>
  <figcaption>${total} jobs in an example factory. Dashed marks show local reports. <button type="button" class="factory-pause" aria-label="Pause motion" title="Pause motion" hidden>Ⅱ</button></figcaption>
</figure>`
  const sidebar = `<div class="factory-rings" role="group" aria-label="Example resource sidebar">
    ${rings.map(ring).join('')}
    <span class="factory-hint">Demo sidebar. Choose a ring.</span>
  </div>`
  return { figure, sidebar, marks }
}
