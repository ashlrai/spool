// The page's scroll story as one moving picture for the README. It asks the page
// for its four shapes and writes them down as an SVG, so it stays sharp at any
// size, and a still for people who asked for less motion. The still is also what
// shows where somebody shares a link to the site.
// Serve site/ first, then: node brand/film.mjs http://127.0.0.1:4173/
import { createRequire } from 'node:module'
import { readFileSync, writeFileSync } from 'node:fs'
const { chromium } = createRequire(new URL('../desktop/', import.meta.url))('@playwright/test')
const file = path => new URL('../' + path, import.meta.url)
const W = 1280, H = 640, TURN = 46 // TURN: seconds to go round the loop
// When each shape stands, in seconds. The last one goes back to the first.
const AT = { tangle: [0, 2.2], map: [4.2, 7.4], night: [9, 12.6], loop: [14.8, 18.6], end: 21 }
const WORDS = ['Every tool in one loop', 'Room for all of them', 'A good night’s work', 'Then round the loop again']

const browser = await chromium.launch()
const page = await browser.newPage({ viewport: { width: W, height: H }, colorScheme: 'light', reducedMotion: 'reduce' })
await page.route('**/site.js', async route => {
  const made = (await (await route.fetch()).text()).replace('shapes = [tangle(), map(box), night(box), loop(box)]',
    '$&; window.film = {tools, hub, time, ring, shapes}')
  await route.fulfill({ body: made, contentType: 'text/javascript' })
})
await page.goto(process.argv[2])
await page.addStyleTag({ content: '.top, .step > :not(h1, h2) {display: none !important} h1 {font-size: 74px !important}' })
await page.waitForTimeout(600)
const { tools, shapes, hub, night, ring } = await page.evaluate(({ TURN, AT }) => {
  const away = u => Math.hypot(...ring.at(u).map((v, k) => v - ring.at(ring.cross)[k]))
  const { tools, hub, time: { lanes, runs, kept, step, x0, base, start, stop, x, y }, ring, shapes } = window.film
  return {
    tools, hub, shapes: shapes.map(s => ({ at: s.at, line: s.line.map(l => [...l]) })),
    ring: { behind: ring.behind, size: ring.size, band: ring.band, cross: ring.cross,
      // Where the thread on its way back passes under the other.
      under: Array.from({ length: 999 }, (_, i) => i / 999 * ring.behind).reduce((best, u) => away(u) < away(best) ? u : best),
      // A little longer than its share, so that no seam shows, but not across the change of color.
      line: tools.map((_, i) => { const from = ring.cut(i), to = ring.cut(i + 1), more = to > .999 ? -1e-6 : Math.abs(to - ring.behind) < 1e-9 ? 0 : .001
        return Array.from({ length: 24 }, (_, j) => ring.at(from + (to + more - from) * j / 23)).flat() }),
      mid: tools.map((_, i) => (ring.cut(i) + ring.cut(i + 1)) / 2),
      // Where each tool is, ten times a second, from the time the first one arrives.
      way: tools.map((_, i) => Array.from({ length: 80 }, (_, j) => ring.at(i / tools.length + j * .1 / TURN))) },
    night: { x0, base, step, lanes: lanes.map(l => ({ name: l.name, y: l.y, middle: l.middle, tool: l.tool })),
      runs: runs.map(r => ({ u: x(r.from), w: x(r.to), v: y(r), judged: r.judged, froze: r.froze, landed: r.landed })),
      kept: kept.map(c => ({ at: x(c.at), runs: c.runs.map(r => ({ from: x(r.from), to: x(r.to), v: y(r) })) })),
      hours: Array.from({ length: 40 }, (_, i) => (Math.ceil(start / 18e5) + i) * 18e5).filter(h => h < stop)
        .map(h => [x(h), new Date(h).toLocaleTimeString('en-US', { hour: 'numeric', minute: '2-digit', timeZone: 'America/New_York' })]) },
  }
}, { TURN, AT })

const n = tools.length, r1 = v => +v.toFixed(1), clamp = v => Math.min(1, Math.max(0, v))
const T = v => +(clamp(v / AT.end)).toFixed(4)

/* Two curves through a sampled line: enough for every shape, and easy to turn
   into each other. The line of the map is straight up to its first bend. */
function curves(line) {
  const p = Array.from({ length: line.length / 2 }, (_, j) => [line[2 * j], line[2 * j + 1]]), last = p.length - 1
  let cut = p.findIndex(q => Math.abs(q[1] - p[0][1]) > .01) - 1
  if (cut < 2 || cut > last - 3) cut = last >> 1
  const part = (a, b) => {
    const d = (i, s) => [0, 1].map(k => (-3 * p[i][k] + 4 * p[i + s][k] - p[i + 2 * s][k]) / 2 * (b - a) / 3)
    const u = d(a, 1), w = d(b, -1)
    return [[p[a][0] + u[0], p[a][1] + u[1]], [p[b][0] + w[0], p[b][1] + w[1]], p[b]]
  }
  return 'M' + p[0].map(r1) + 'C' + [...part(0, cut), ...part(cut, last)].flat().map(r1)
}

// What a value is before it moves. A still has the values of its moment.
let still = 0
const base = stops => stops.findLast(([t]) => t <= still)[1]

/* One value over time. Stops are [second, value]. It moves evenly inside a
   shape and starts and lands softly between two. */
function over(name, stops, { type = '', soft = true, tag = 'animate' } = {}) {
  if (stops.some((s, i) => i && T(s[0]) < T(stops[i - 1][0]))) throw Error(name + ' goes back in time: ' + stops.map(s => s[0]))
  if (still || stops.every(([, v]) => v === stops[0][1])) return ''
  const splines = stops.slice(1).map((s, i) => soft && s[0] - stops[i][0] > .5 && s[2] !== 'even' ? '.45 0 .2 1' : '0 0 1 1').join(';')
  return `<${tag} attributeName="${name}"${type && ` type="${type}"`} values="${stops.map(s => s[1]).join(';')}" keyTimes="${stops.map(s => T(s[0])).join(';')}" calcMode="spline" keySplines="${splines}" dur="${AT.end}s" repeatCount="indefinite"/>`
}

// Tools do not leave together. Only onto the loop do they go in line.
const leave = [0, 1, 2, 3].map(k => i => {
  const [from, to] = [[AT.tangle[1], AT.map[0]], [AT.map[1], AT.night[0]], [AT.night[1], AT.loop[0]], [AT.loop[1], AT.end]][k]
  const late = k === 2 ? i / n * .62 : k === 3 ? (1 - i / n) * .4 : (i * 7 % n) / n * .34, rest = k === 2 ? .38 : k === 3 ? .6 : .66
  return [from + (to - from) * late, from + (to - from) * (late + rest)]
})
const even = stops => stops.map(([t, v]) => [t, v, 'even'])
// A group that is there from one second to another.
const shown = (from, to, inside, stops = [[0, 0], [from - .5, 0], [from, 1], [to, 1], [to + .4, 0], [AT.end, 0]]) =>
  still && !base(stops) ? '' : `<g opacity="${base(stops)}">${over('opacity', even(stops))}${inside}</g>`

function picture(dark, at = 0) {
  still = at
  const c = dark
    ? { paper: '#0d1117', ink: '#f2f4fa', soft: '#a6acc4', line: '#30343f', bead: '#262a34', dye: '#a2afff', behind: '#5a68dd' }
    : { paper: '#ffffff', ink: '#171a3d', soft: '#575c7c', line: '#dfe2f2', bead: '#ffffff', dye: '#3f4bd1', behind: '#a2afff' }
  const [tangle, map, dusk] = shapes
  const bead = tool => `<circle r="30.5" fill="${c.bead}" stroke="${c.line}" stroke-width="1.2"/><use href="#${tool}" x="-17" y="-17" width="34" height="34"/>`

  const threads = [], gaps = []
  tools.forEach((tool, i) => {
    const [a, b, d, e] = [0, 1, 2, 3].map(k => leave[k](i)), back = ring.mid[i] < ring.behind
    const own = tool.thread || c.ink, dye = back ? c.behind : c.dye, d4 = curves(ring.line[i])
    const path = [[0, curves(tangle.line[i])], [a[0], curves(tangle.line[i])], [a[1], curves(map.line[i])], [b[0], curves(map.line[i])],
      [b[1], curves(dusk.line[i])], [d[0], curves(dusk.line[i])], [d[1], d4], [e[0], d4], [e[1], curves(tangle.line[i])], [AT.end, curves(tangle.line[i])]]
    const swell = [[0, 2.4], [a[0], 2.4], [a[1], 2], [b[0], 2], [b[1], 1], [d[0], 1], [d[1], 3], [AT.loop[0] + .5, r1(ring.band)], [AT.loop[1] - .2, r1(ring.band)], [Math.max(e[0], AT.loop[1] + .1), 3], [e[1] + .01, 2.4], [AT.end, 2.4]]
    const tone = [[0, own], [b[0], own], [b[1], dye], [e[0], dye], [e[1], own], [AT.end, own]]
    const faint = [[0, .92], [a[0], .92], [a[1], .8], [b[0], .8], [b[1], .09], [d[0], .09], [d[1], 1], [e[0], 1], [e[1], .92], [AT.end, .92]]
    const text = `<path fill="none" d="${base(path)}" stroke="${base(tone)}" stroke-width="${base(swell)}" opacity="${base(faint)}">${over('d', path)}${over('stroke-width', swell)}${over('stroke', tone)}${over('opacity', faint)}</path>`
    threads.push([back, text])
    // The part behind stops just short of the part in front.
    if (Math.abs(ring.mid[i] - ring.cross) < .06) gaps.push(`<path d="${d4}"/>`)
  })

  const beads = tools.map((tool, i) => {
    const [a, b, d, e] = [0, 1, 2, 3].map(k => leave[k](i)), way = ring.way[i], [tx, ty, ts] = tangle.at[i], [mx, my, ms] = map.at[i], [nx, ny, ns, , na] = dusk.at[i]
    const p = (x, y) => r1(x) + ' ' + r1(y), sway = [Math.sin(i * 1.7) * 4, Math.cos(i * 2.3) * 4]
    const on = t => p(...way[Math.round((t - AT.night[1]) * 10)]), ride = []
    for (let t = Math.ceil(d[1] * 2 + .2) / 2; t < e[0] - .1; t += .5) ride.push([t, on(t), 'even'])
    const place = [[0, p(tx, ty)], [AT.tangle[1] / 2, p(tx + sway[0], ty + sway[1])], [a[0], p(tx, ty)], [a[1], p(mx, my)], [b[0], p(mx, my)], [b[1], p(nx, ny)], [d[0], p(nx, ny)],
      [d[1], on(d[1])], ...ride, [e[0], on(e[0]), 'even'], [e[1], p(tx, ty)], [AT.end, p(tx, ty)]]
    const k = v => +(v / 62).toFixed(3), sr = k(ring.size)
    const size = [[0, k(ts)], [a[0], k(ts)], [a[1], k(ms)], [b[0], k(ms)], [b[1], k(ns)], [d[0], k(ns)], [d[1], sr], [e[0], sr], [e[1], k(ts)], [AT.end, k(ts)]]
    // On its way back it goes under the crossing.
    const when = u => AT.night[1] + (u - i / n) * TURN, into = when(ring.under - .021), out = when(ring.under + .021)
    const under = [[into - .3, 1], [into, 0], [out, 0], [out + .3, 1]].filter(([t]) => t > d[1] - .1 && t < e[0])
    const hid = into < d[1] && out > d[1]
    const light = [[0, 1], [b[0], 1], [b[1], na], [d[0], na], [d[1] - .1, hid ? 0 : 1], ...under, [e[0], under.length ? under.at(-1)[1] : hid ? 0 : 1], [e[0] + .3, 1], [AT.end, 1]]
    return `<g transform="translate(${base(place)})" opacity="${base(light)}">${over('transform', place, { type: 'translate', tag: 'animateTransform' })}${over('opacity', even(light))}<g transform="scale(${base(size)})">${over('transform', size, { type: 'scale', tag: 'animateTransform' })}${bead(tool.mark)}</g></g>`
  })

  const text = (x, y, words, size, weight = 500, fill = c.soft, extra = '') => `<text x="${r1(x)}" y="${r1(y)}" font-size="${size}" font-weight="${weight}" fill="${fill}"${extra}>${words}</text>`
  const jobs = Array.from({ length: 10 }, (_, j) => {
    const left = tools.findIndex(t => t.group === 3), out = j % 2, i = out ? left + (j * 13) % (n - left) : (j * 17) % left
    const from = AT.map[0] + .1 + (j >> 1) * .5 + out * .7, to = from + .7
    return `<circle r="4.5" fill="${out ? c.dye : tools[i].thread || c.ink}" opacity="0">${over('opacity', even([[0, 0], [from, 0], [from + .02, 1], [to, 1], [to + .02, 0], [AT.end, 0]]))}<animateMotion path="${curves(map.line[i])}" keyPoints="${out ? '1;1;0;0' : '0;0;1;1'}" keyTimes="0;${T(from)};${T(to)};1" calcMode="linear" dur="${AT.end}s" repeatCount="indefinite"/></circle>`
  })
  const thick = Math.min(13, night.step * .56), bars = night.runs.map(r => {
    const whole = r.landed && !r.froze, fill = r.judged ? c.behind : c.dye
    return `<rect x="${r1(r.u)}" y="${r1(r.v - thick / 2)}" width="${r1(Math.max(thick, r.w - r.u))}" height="${r1(thick)}" rx="${r1(thick / 2)}" fill="${whole ? fill : c.paper}" stroke="${whole ? fill : r.froze ? c.ink : c.behind}"/>`
  }).join('')
  const hand = night.kept.map(k => k.runs.map((r, i) => {
    const to = k.runs[i + 1], w = to ? to.from : k.at, z = to ? to.v : night.base, m = Math.max(12, (w - r.to) / 2)
    return `M${r1(r.to)} ${r1(r.v)}C${[r.to + m, r.v, w - m, z, w, z].map(r1)}`
  }).join('')).join('')
  const merged = night.kept.map(k => `<circle cx="${r1(k.at)}" cy="${r1(night.base)}" r="${r1(thick * .55)}"/>`).join('')
  const twin = night.lanes.filter((l, i) => night.lanes.findIndex(o => o.tool === l.tool) !== i).map(l => `<g transform="translate(${r1(night.x0 - 38)} ${r1(l.middle)}) scale(${(40 / 62).toFixed(3)})">${bead(tools[l.tool].mark)}</g>`).join('')

  // Marks come from the page's own sprite. One color ones take the ink.
  const sprite = readFileSync(file('site/logos.svg'), 'utf8')
  const cells = [...sprite.matchAll(/<svg x="\d+" y="\d+" width="64" height="64" (viewBox="[^"]+"[^>]*)>([\s\S]*?)<\/svg>/g)], names = [...sprite.matchAll(/<view id="([^"]+)"/g)].map(m => m[1])
  const marks = tools.map(t => {
    const [, head, body] = cells[names.indexOf(t.mark)]
    return t.thread ? `<symbol id="${t.mark}" ${head}>${body}</symbol>` : `<symbol id="${t.mark}" ${head.replace(/ fill="[^"]*"/, '')} fill="${c.ink}">${body.replace(/ fill="(?!none)[^"]*"/g, '')}</symbol>`
  }).join('')
  const font = readFileSync(file('site/spool.woff2')).toString('base64')
  const logo = readFileSync(file('site/mark.svg'), 'utf8').replace('<svg ', `<svg x="${r1(hub.x - hub.size / 2)}" y="${r1(hub.y - hub.size / 2)}" width="${r1(hub.size)}" height="${r1(hub.size)}" `).replace('id="m"', 'id="hub"').replace('url(#m)', 'url(#hub)')
  const times = [[0, AT.tangle[1]], AT.map, AT.night, AT.loop]
  const heads = WORDS.map((words, k) => {
    const [a, b, ...rest] = words.toLowerCase().split(' '), size = k ? 84 : 74, y = H / 2 - 12
    const text = `<text x="56" y="${y}" font-size="${size}">${a} ${b}</text><text x="56" y="${r1(y + size * .98)}" font-size="${size}">${rest.join(' ')}</text>`
    if (still) return k ? '' : text
    return k ? shown(times[k][0] - .2, times[k][1] + .1, text)
      : shown(0, 0, text, [[0, 1], [AT.tangle[1] + .1, 1], [AT.tangle[1] + .5, 0], [AT.end - .7, 0], [AT.end - .2, 1], [AT.end, 1]])
  }).join('')
  const play = [[0, night.x0 - 4], [AT.night[0] - .3, night.x0 - 4], [AT.night[1] - 1, W], [AT.end, W]].map(([t, v]) => [t, r1(v - night.x0 + 8), 'even'])

  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${W} ${H}" font-family="system-ui, -apple-system, 'Segoe UI', sans-serif">
<title>Every tool in one loop</title>
<style>@font-face{font-family:Spool;src:url(data:font/woff2;base64,${font}) format("woff2")}@font-palette-values --night{font-family:Spool;base-palette:1}.head{font-family:Spool,system-ui,sans-serif;fill:${c.ink}${dark ? ';font-palette:--night' : ''}}</style>
<defs>${marks}<clipPath id="so-far"><rect x="${r1(night.x0 - 8)}" y="0" height="${H}" width="0">${over('width', play)}</rect></clipPath></defs>
${threads.filter(t => t[0]).map(t => t[1]).join('')}
${shown(0, 0, `<g fill="none" stroke="${c.paper}" stroke-width="${r1(ring.band + ring.size * .5)}">${gaps.join('')}</g>`, [[0, 0], [AT.loop[0] + .1, 0], [AT.loop[0] + .4, 1], [AT.loop[1] - .1, 1], [AT.loop[1] + .1, 0], [AT.end, 0]])}
${threads.filter(t => !t[0]).map(t => t[1]).join('')}
${shown(...AT.map, jobs.join('') + logo + hub.labels.map(([words, x, y]) => text(x, y, words, 15, 600, c.ink)).join(''))}
${shown(...AT.night, `<g clip-path="url(#so-far)"><path d="${hand}" fill="none" stroke="${c.behind}" stroke-width="1.5"/>${bars}<g fill="${c.ink}">${merged}</g></g>${twin}<g paint-order="stroke" stroke="${c.paper}" stroke-width="5">${night.lanes.map(l => text(night.x0, l.y - 5, l.name, 14)).join('')}${text(night.x0, night.base - 12, night.kept.length + ' merged', 14)}</g>${night.hours.map(([x, words]) => text(x, night.base + 30, words, 14, 500, c.soft, ' text-anchor="middle"')).join('')}`)}
${beads.join('')}
<g class="head">${heads}</g>
</svg>
`
}
for (const [name, at] of [['story', 0], ['story-still', AT.loop[0] + 1]]) {
  writeFileSync(file(`docs/images/${name}.svg`), picture(false, at))
  writeFileSync(file(`docs/images/${name}-dark.svg`), picture(true, at))
}
await page.setContent(`<body style="margin:0">${picture(false, AT.loop[0] + 1)}</body>`)
await page.waitForTimeout(600)
await page.screenshot({ path: file('site/og.png').pathname })
await browser.close()
