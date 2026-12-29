/* The public Dec 23 illustration, not a live reading. Its original SVG remains
   available in the docs. Use its exact loop geometry and full vector marks,
   without bringing the embedded font or the old dashed animation into the page. */
const front = 'M242 63A39 39 0 1 0 274.36 123.77L303.64 80.23A39 39 0 1 1 336 141'
const back = 'M242 63A39 39 0 0 1 274.36 80.23L303.64 123.77A39 39 0 0 0 336 141'
const track = front + 'A39 39 0 0 1 303.64 123.77L274.36 80.23A39 39 0 0 0 242 63Z'
const active = [['zai', 'Z.ai', 4, 0, 242, 63], ['devin', 'Devin', 9, 0.2, 221.15, 134.96], ['grok', 'Grok', 5, 0.4, 296.89, 90.27], ['gemini', 'Gemini', 5, 0.6, 373.46, 91.15]]
const resources = [['openai', 'OpenAI', 0], ['claude', 'Claude, ring 1', 8], ['claude', 'Claude, ring 2', 8], ['qwen', 'Qwen', 98.85]]
const marks = [...new Set([...active, ...resources].map(([mark]) => mark))]

export function factoryIllustration(archive) {
  // Fail clearly if the dated source changes; its numbers are not invented or queried.
  const shown = [...archive.matchAll(/<use href="#mark-([\w-]+)"[^>]*\/><text[^>]*>(\d+)<\/text>/g)].map(([, mark, count]) => [mark, Number(count)])
  const rings = [...archive.matchAll(/<g transform="rotate\(-90[^]*?<\/svg><\/g>(?:<g opacity="0.45">)?<use href="#mark-([\w-]+)"/g)].map(([part, mark]) => [mark, Math.round(Number(part.match(/stroke-dasharray="([\d.]+), 100"/)?.[1] ?? 0) * 100) / 100])
  const expected = rows => rows.map(([mark, , value]) => [mark, value])
  if (!archive.includes('The factory that builds Spool, December 23, 2026') ||
      !archive.includes(front) || !archive.includes(back) ||
      JSON.stringify(shown) !== JSON.stringify(expected(active)) ||
      JSON.stringify(rings) !== JSON.stringify(expected(resources))) throw new Error('The public factory illustration changed; review its dated labels too.')
  const symbols = marks.map(mark => {
    const symbol = archive.match(new RegExp(`<symbol id="mark-${mark}"[^]*?</symbol>`))?.[0]
    if (!symbol) throw new Error(`Missing factory mark: ${mark}`)
    return symbol.replaceAll('mark-', 'factory-mark-')
  }).join('')
  const use = (mark, x, y, size) => `<use href="#factory-mark-${mark}" x="${x}" y="${y}" width="${size}" height="${size}"/>`
  return `<figure class="drawn factory-illustration" aria-label="Archived factory illustration">
  <svg class="factory-loop" viewBox="190 50 198 104" role="img" aria-label="Z.ai: 4 jobs; Devin: 9; Grok: 5; Gemini: 5, in the December 23 snapshot">
    <defs>${symbols}<mask id="factory-crossing" maskUnits="userSpaceOnUse" x="190" y="50" width="198" height="104"><path fill="#fff" d="M190 50h198v104H190Z"/><path d="${front}" fill="none" stroke="#000" stroke-width="35"/></mask></defs>
    <path class="factory-rear" d="${back}" mask="url(#factory-crossing)" fill="none" stroke-width="26"/>
    <path class="factory-front" d="${front}" fill="none" stroke-width="26"/>
    <path class="factory-track" d="${track}" fill="none" stroke="none"/>
    ${active.map(([mark, name, count, phase, x, y]) => `<g class="factory-bead" data-phase="${phase}" transform="translate(${x} ${y})"><title>${name}: ${count} jobs in this snapshot</title><rect x="-13" y="-7.5" width="26" height="15" rx="7.5"/>${use(mark, -10, -5, 10)}<text x="2" y="3.2" font-size="9" font-weight="650">${count}</text></g>`).join('')}
  </svg>
  <div class="factory-rings" role="group" aria-label="Resources in the archived snapshot">
    ${resources.map(([mark, name, left]) => `<details name="factory-resource"><summary aria-label="${name}: ${left}% left in this snapshot" data-tip="${name}: ${left}% left"><svg viewBox="0 0 36 36" aria-hidden="true"><circle cx="18" cy="18" r="16" class="factory-ring-track"/>${left > 0 ? `<circle cx="18" cy="18" r="16" class="factory-ring-value" pathLength="100" stroke-dasharray="${left} 100" transform="rotate(-90 18 18)"/>` : ''}${use(mark, 8, 8, 20)}</svg></summary><span class="factory-detail">${name}: ${left}% left in this snapshot.</span></details>`).join('')}
  </div>
  <figcaption>The factory that builds Spool, December 23, 2026. Archived view, not live usage. <button type="button" class="factory-pause" aria-label="Pause motion" title="Pause motion" hidden>Ⅱ</button></figcaption>
</figure>`
}
