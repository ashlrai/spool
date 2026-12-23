'use strict'
const one = (s, el = document) => el.querySelector(s)
const all = (s, el = document) => [...el.querySelectorAll(s)]
const {PI, cos, sin, min, max, hypot, floor} = Math
const clamp = v => min(1, max(0, v))
const ease = v => v * v * (3 - 2 * v)
const mix = (a, b, p) => a + (b - a) * p
// Safari 15 has no round corners. Everything else of the picture works there.
CanvasRenderingContext2D.prototype.roundRect ??= function (...box) { this.rect(...box.slice(0, 4)) }

/* One picture, four shapes: a tangle, a map, a night and a loop. Every tool
   keeps its bead and its piece of thread from one shape to the next. */
function story(canvas) {
  const root = one('.story'), words = one('.words'), steps = all('.step'), marks = all('[data-mark]'), pictures = [canvas]
  const still = matchMedia('(prefers-reduced-motion: reduce)'), dark = matchMedia('(prefers-color-scheme: dark)'), small = matchMedia('(max-width: 900px)')
  const POINTS = 24, CELL = 128, ROW = 8, TURN = 110 // TURN: seconds to go round the loop
  const sprite = new Image(), logo = new Image(), beads = document.createElement('canvas')
  let ctx = canvas.getContext('2d'), W, H, wide, whole, pinned, stride, part, color, tools, groups, shapes, hub, time, ring, spots = [], hot = -1, asked = 0, seed
  let calm = still.matches, at = 0, last = 0, moved = 0
  // The pictures on the screen, and since when each part has been there.
  const seen = new Set(pictures), began = []

  const random = () => (seed = seed * 16807 % 2147483647) / 2147483647
  const thread = at => Float64Array.from({length: POINTS * 2}, (_, j) => at((j >> 1) / (POINTS - 1))[j & 1])
  const type = (size, weight = 500) => { ctx.font = `${weight} ${size}px system-ui, sans-serif` }

  /* A bead is a small disc with a mark on it. Each is drawn once, and copied. */
  function paint() {
    const style = getComputedStyle(document.documentElement)
    color = Object.fromEntries(['paper', 'ink', 'soft', 'line', 'dye', 'behind', 'bead'].map(n => [n, style.getPropertyValue('--' + n).trim()]))
    beads.width = ROW * CELL
    beads.height = Math.ceil(marks.length / ROW) * CELL
    const c = beads.getContext('2d'), cell = document.createElement('canvas'), m = cell.getContext('2d')
    cell.width = cell.height = CELL
    marks.forEach((el, i) => {
      const x = i % ROW * CELL, y = floor(i / ROW) * CELL, s = sprite.width / ROW
      c.beginPath()
      c.arc(x + CELL / 2, y + CELL / 2, CELL / 2 - 3, 0, 2 * PI)
      c.fillStyle = color.bead
      c.fill()
      c.lineWidth = 2.5
      c.strokeStyle = color.line
      c.stroke()
      m.globalCompositeOperation = 'source-over'
      m.clearRect(0, 0, CELL, CELL)
      if (sprite.naturalWidth) m.drawImage(sprite, i % ROW * s, floor(i / ROW) * s, s, s, 30, 30, CELL - 60, CELL - 60)
      if (!el.dataset.thread) { // A mark without a color of its own takes the ink.
        m.globalCompositeOperation = 'source-in'
        m.fillStyle = color.ink
        m.fillRect(0, 0, CELL, CELL)
      }
      c.drawImage(cell, x, y)
    })
  }

  function measure() {
    const dpr = min(2, devicePixelRatio || 1)
    wide = !small.matches
    // On a phone the words stay with the picture, below it or beside it. Where
    // they leave it no room, each part has a picture of its own.
    root.classList.remove('plain') // Its pictures would count as words.
    root.classList.toggle('pinned', pinned = !wide && !calm)
    const text = steps[1].getBoundingClientRect(), above = text.top - words.getBoundingClientRect().top, beside = text.right < innerWidth * .7
    const room = words.clientHeight
    if (pinned && (beside ? room < text.height + 24 : above < 240)) root.classList.toggle('pinned', pinned = false)
    root.classList.toggle('plain', !wide && !pinned)
    root.classList.toggle('calm', calm)
    if (!wide && !pinned) for (const el of steps.slice(pictures.length)) {
      const picture = document.createElement('canvas')
      pictures.push(picture)
      el.prepend(picture)
      watch.observe(picture)
    }
    W = canvas.clientWidth
    H = canvas.clientHeight
    seed = 11
    for (const el of pictures) {
      el.width = W * dpr
      el.height = H * dpr
      el.getContext('2d').setTransform(dpr, 0, 0, dpr, 0, 0)
    }
    ctx = canvas.getContext('2d')
    // How far to scroll from one part to the next. The first is there as soon as the picture stands.
    stride = (root.offsetHeight - steps[0].offsetHeight - H) / 2.8
    const left = wide ? max(...steps.slice(1).map(s => s.getBoundingClientRect().left + 480)) + 46 : pinned && beside ? text.right + 20 : 16
    const box = {x: left, y: wide ? 96 : 14, w: W - left - (wide ? 48 : 16), h: wide ? H - 140 : (!pinned ? H : beside ? room : above) - 28}
    whole = wide || min(box.w, box.h) > 600
    groups = all('.tools section').map(el => {
      const mine = all('[data-mark]', el)
      return {name: one('h3', el).textContent.split(wide ? '\n' : ' and ')[0], mine: whole ? mine : mine.slice(0, mine.length / 2)}
    })
    tools = groups.flatMap((g, group) => g.mine.map(el => (
      {name: el.textContent, mark: el.dataset.mark, thread: el.dataset.thread, cell: marks.indexOf(el), group})))
    shapes = [tangle(), map(box), night(box), loop(box)]
    // Each is finished before anybody sees it. So none is ever empty, whatever happens next.
    if (!wide && !pinned) pictures.forEach((el, k) => { ctx = el.getContext('2d'); show(k, 0, 1) })
  }

  function tangle() {
    const top = steps[0].getBoundingClientRect().top, size = whole ? 50 : 38, deep = pinned ? H * .8 : H, at = []
    const text = wide ? [...steps[0].children].map(el => el.getBoundingClientRect()) : []
    const taken = ([x, y]) => text.some(r => x > r.left - 46 && x < r.right + 40 && y > r.top - top - 40 && y < r.bottom - top + 40)
    while (at.length < tools.length) {
      let best, far = -1
      for (let t = 0; t < 6; t++) {
        const a = random() * 2 * PI, r = random() ** .6
        const p = wide ? [W * .73 + cos(a) * r * W * .36, H * .53 + sin(a) * r * H * .52] : [random() * W, random() * deep]
        if (taken(p) || p[1] < (wide ? 84 : 24) || p[1] > H - 24 || p[0] > W - 20 || p[0] < 20) continue
        const near = min(1e4, ...at.map(q => hypot(p[0] - q[0], p[1] - q[1])))
        if (near > far) [best, far] = [p, near]
      }
      if (best) at.push(best)
    }
    // The thread goes on to one of the nearest, and now and then right across.
    const next = [], from = [], free = new Set(at.keys())
    const away = (a, b) => hypot(at[a][0] - at[b][0], at[a][1] - at[b][1])
    let here = 0
    free.delete(0)
    while (free.size) {
      const near = [...free].sort((a, b) => away(a, here) - away(b, here))
      const to = near[floor(random() * (random() < .24 ? 1 : .12) * near.length)]
      next[here] = to
      from[to] = here
      free.delete(here = to)
    }
    next[here] = 0
    from[0] = here
    // It bends on its way through each bead, but never folds.
    const way = at.map((_, i) => Math.atan2(at[next[i]][1] - at[from[i]][1], at[next[i]][0] - at[from[i]][0]) + (random() - .5) * 2.6)
    const hold = (x, y) => wide ? [min(W + 80, max(W * .42, x)), min(H + 60, max(92, y))] : [x, max(8, y)]
    return {
      at: at.map(([x, y]) => [x, y, size * (.82 + random() * .5), (random() - .5) * 1.1, 1]),
      line: at.map((a, i) => {
        const j = next[i], d = at[j], bend = 30 + away(i, j) * .55
        const b = hold(a[0] + cos(way[i]) * bend, a[1] + sin(way[i]) * bend), c = hold(d[0] - cos(way[j]) * bend, d[1] - sin(way[j]) * bend)
        return thread(t => [0, 1].map(k => (1 - t) ** 3 * a[k] + 3 * (1 - t) ** 2 * t * b[k] + 3 * (1 - t) * t * t * c[k] + t ** 3 * d[k]))
      }),
      width: 2.4, alpha: .92, own: 1,
    }
  }

  /* Who works on the left, what they work with on the right, Spool between. On
     a phone the ones are above it and the others below. */
  function map(box) {
    const deep = whole ? 4 : 2, label = wide ? 34 : 18, gap = 12, at = [], line = []
    const rows = g => Math.ceil(g.mine.length / deep), long = side => side.reduce((n, g) => n + rows(g), 0)
    const sides = [groups.slice(0, 3), groups.slice(3)], most = max(...sides.map(long))
    const cell = wide ? min(58, box.w * .32 / deep, (box.h - 4 * label - 3 * gap) / most) : min(64, (box.w - 3 * gap) / most, (box.h - 2 * label) / (2 * deep + 2))
    const turn = (u, v) => wide ? [u, v] : [v, u] // u leads to Spool, v along the groups.
    hub = {x: box.x + box.w / 2, y: box.y + box.h / 2, size: cell * (wide ? 2 : 1.6), labels: []}
    const [u0, v0] = turn(hub.x, hub.y), reach = wide ? box.w / 2 : min(box.h / 2 - label, cell * (deep + 3)), near = reach - deep * cell
    type(12, 600)
    sides.forEach((side, right) => {
      const start = right ? u0 + near : u0 - reach, edge = right ? start : u0 - near
      let v = v0 - (long(side) * cell + (wide ? side.length * label : 0) + (side.length - 1) * gap) / 2, row = 0
      for (const {name, mine} of side) {
        if (wide) hub.labels.push([name, start + 6, (v += label) - 13])
        else hub.labels.push([name, min(v + 5, box.x + box.w - ctx.measureText(name).width), right ? u0 + reach + 14 : u0 - reach - 6])
        mine.forEach((_, i) => {
          const c = i % deep, r = floor(i / deep), u = start + (c + .5) * cell, w = v + (r + .5) * cell
          const end = v0 + (row + r - (long(side) - 1) / 2) * hub.size * .09 + (c - (deep - 1) / 2) * 1.6
          at.push([...turn(u, w), cell * .8, 0, 1])
          line.push(thread(t => {
            const q = mix(u, u0, t)
            return turn(q, mix(w, end, ease(clamp((q - edge) / (u0 - edge)))))
          }))
        })
        row += Math.ceil(mine.length / deep)
        v += Math.ceil(mine.length / deep) * cell + gap
      }
    })
    return {at, line, width: 2, alpha: .8, own: 1}
  }

  /* Every bar is a run from the table on the page. */
  function night(box) {
    const lanes = [], runs = [], kept = [], when = el => Date.parse(el.dateTime.slice(0, 19) + 'Z') // As the clock there said it.
    for (const tr of all('#night tbody tr')) {
      const landed = tr.dataset.state === 'landed'
      const mine = all('[data-lane]', tr).map(el => {
        const [from, to] = all('time', el).map(when), id = el.dataset.lane
        let lane = lanes.find(l => l.id === id)
        if (!lane) lanes.push(lane = {id, name: el.firstChild.textContent.trim(), rows: [], tool: tools.findIndex(t => t.mark === el.dataset.tool)})
        return {from, to, lane, landed, froze: el.dataset.end === 'stopped', judged: el.parentElement.cellIndex === 2}
      })
      runs.push(...mine)
      if (landed) kept.push({at: when(one('td:last-child time', tr)), runs: mine.filter(r => !r.froze)})
    }
    lanes.sort((a, b) => a.name.localeCompare(b.name))
    runs.sort((a, b) => a.from - b.from)
    for (const r of runs) { // Runs at the same time take a line each.
      r.row = r.lane.rows.findIndex(end => end < r.from)
      if (r.row < 0) r.row = r.lane.rows.length
      r.lane.rows[r.row] = r.to
    }
    // On a phone the key stands above the picture, and everything is closer together.
    const key = one('.key'), top = pinned ? key.offsetTop + key.offsetHeight + 4 : box.y, room = box.y + box.h - top, foot = wide ? 40 : 26
    const start = min(...runs.map(r => r.from)) - 3e5, stop = max(...runs.map(r => r.to)) + 1e5
    const count = lanes.reduce((n, l) => n + l.rows.length, 0), x0 = box.x + (wide ? 58 : 40), x1 = box.x + box.w
    const steps = head => min(27, (room - 30 - foot - lanes.length * (head + 4)) / (count + 1.5)), head = wide ? 22 : steps(16) > 9 ? 16 : 3, step = steps(head)
    let y = top + (room - count * step - lanes.length * (head + 4) - step * 1.5 - 30) / 2
    for (const l of lanes) {
      l.y = y + head
      l.middle = l.y + l.rows.length * step / 2
      y = l.y + l.rows.length * step + 4
    }
    const x = t => mix(x0, x1, (t - start) / (stop - start)), hours = [], every = wide ? 18e5 : 36e5
    for (let h = Math.ceil(start / every) * every; h < stop; h += every) {
      hours.push([`${floor(h / 36e5) % 12 || 12}:${h % 36e5 ? 30 : '00'} ${h / 36e5 % 24 < 12 ? 'AM' : 'PM'}`, x(h)])
    }
    const base = y + step * 1.1, rails = [...lanes.flatMap(l => l.rows.map((_, r) => l.y + (r + .5) * step)), base]
    time = {named: head > 9, lanes, runs, kept, hours, step, x0, base, start, stop, x, y: r => r.lane.y + (r.row + .5) * step}
    return {
      at: tools.map((_, i) => {
        const lane = lanes.find(l => l.tool === i)
        return lane ? [box.x + 20, lane.middle, wide ? 40 : 30, 0, 1] : [mix(x0, x1, (i + .5) / tools.length), rails[i % rails.length], 6, 0, 0]
      }),
      line: tools.map((_, i) => thread(t => [mix(x0, x1, t), rails[i % rails.length]])),
      width: 1, alpha: .09, own: 0,
    }
  }

  /* The thread round two reels, as in the name, starting with the part behind. */
  function loop(box) {
    const upright = !wide && box.h > box.w, long = upright ? min(box.h, box.w * 1.9) : min(box.w, box.h * 1.9)
    const r = long / 205 * 39, half = r * 47 / 39, lean = Math.acos(r / half), reach = Math.sqrt(half * half - r * r)
    const turn = (x, a, b) => ({long: Math.abs(b - a) * r, at: t => [x + r * cos(mix(a, b, t)), r * sin(mix(a, b, t))]})
    const across = way => ({long: 2 * reach, at: t => [way * mix(-1, 1, t) * (half - r * cos(lean)), mix(-1, 1, t) * r * sin(lean)]})
    const parts = [turn(-half, -PI / 2, -lean), across(1), turn(half, PI - lean, PI / 2), turn(half, PI / 2, lean - PI), across(-1), turn(-half, lean, 1.5 * PI)]
    const total = parts.reduce((sum, p) => sum + p.long, 0), upto = m => parts.slice(0, m).reduce((sum, p) => sum + p.long, 0) / total
    const x = box.x + box.w / 2, y = box.y + box.h / 2, n = tools.length
    const at = u => {
      let s = (u - floor(u)) * total, p
      for (p of parts) {
        if (s <= p.long) break
        s -= p.long
      }
      const [a, b] = p.at(min(1, s / p.long))
      return upright ? [x - b, y + a] : [x + a, y + b]
    }
    // Each tool's piece lies on one side of the place where the color changes.
    const behind = upto(3), few = Math.round(behind * n)
    const cut = j => j <= few ? behind * j / few : behind + (1 - behind) * (j - few) / (n - few)
    // Where the thread crosses itself, the tools spread out and pass in turn. So one reel holds half a tool more.
    const cross = (upto(4) + upto(5)) / 2, most = floor(n / 2) + .5, size = min(wide ? 52 : 34, total / (most + 2) * .47)
    const reel = (i, m) => (i + 1 + Math.tanh(i / .7) + Math.tanh((i - m) / .7)) / (m + 2) / 2
    const spot = u => {
      const i = (u - floor(u)) * n
      return at(cross + (i < most ? .5 + reel(i, most) : reel(i - most, n - most)))
    }
    ring = {spot, cut, behind, size, band: size * 1.7, cross}
    return { // A little longer than its share, and the part behind at both ends, so that no seam shows.
      line: tools.map((_, i) => thread(t => at(mix(i ? cut(i) : -.001, min(.99999, cut(i + 1) + .001), t)))),
      width: 3, alpha: 1, own: 0,
    }
  }

  /* Where the page is: the number of a shape, and how far on to the next. */
  function where() {
    if (pinned) return min(3, max(0, .5 - steps[0].getBoundingClientRect().bottom / stride))
    const away = steps.map(el => {
      const r = el.getBoundingClientRect()
      return r.top + min(r.height, innerHeight) / 2 - innerHeight / 2
    })
    let k = 0
    while (k < away.length - 2 && away[k + 1] < 0) k++
    return k + clamp(-away[k] / (away[k + 1] - away[k]))
  }

  function stroke(line, width, style) {
    ctx.beginPath()
    ctx.moveTo(line[0], line[1])
    for (let j = 2; j < line.length - 2; j += 2) ctx.quadraticCurveTo(line[j], line[j + 1], (line[j] + line[j + 2]) / 2, (line[j + 1] + line[j + 3]) / 2)
    ctx.lineTo(line[line.length - 2], line[line.length - 1])
    ctx.lineWidth = width
    ctx.strokeStyle = style
    ctx.stroke()
  }

  function dot(x, y, r, style) {
    ctx.beginPath()
    ctx.arc(x, y, r, 0, 2 * PI)
    ctx.fillStyle = style
    ctx.fill()
  }

  function bead(cell, x, y, size, turn = 0, alpha = 1) {
    if (alpha < .01) return
    ctx.save()
    ctx.globalAlpha = alpha
    ctx.translate(x, y)
    ctx.rotate(turn)
    ctx.drawImage(beads, cell % ROW * CELL, floor(cell / ROW) * CELL, CELL, CELL, -size / 2, -size / 2, size, size)
    ctx.restore()
  }

  function draw(now) {
    asked = 0
    const since = k => max(0, now - (began[k] ?? now)) / 1000, night = k => clamp((since(k) - .2) / 6)
    let alive = false
    if (!wide && !pinned) {
      // Each picture comes out of the one before as soon as it is on the screen.
      pictures.forEach((el, k) => {
        if (calm || !seen.has(el)) return
        ctx = el.getContext('2d')
        alive = true
        show(k && k - .8 * (1 - clamp(since(k) / 1.8)), now / 1000, night(k))
      })
    } else if (pinned) {
      // The picture follows the thumb. When that rests, it goes on to the nearer part and never stops between two.
      const rests = now - moved > 160, aim = rests ? Math.round(where()) : where()
      at = Math.abs(aim - at) < .002 ? aim : mix(aim, at, Math.exp((last - now) / 90))
      last = now
      if (part !== (part = Math.round(at))) {
        began[part] = now
        words.classList.toggle('now', part > 0)
        steps.forEach((el, k) => el.classList.toggle('now', k === part))
      }
      alive = show(at, now / 1000, night(2)) || !rests || at !== aim || night(2) < 1
    } else {
      const s = calm ? Math.round(where()) : where()
      alive = show(s, calm ? 0 : now / 1000, clamp((s - 1.55) / .42)) && !calm
    }
    if (alive && pictures.some(el => seen.has(el))) ask()
  }

  /* Draws the way from one shape to the next, and says whether something in it moves by itself. */
  function show(s, t, play) {
    const n = tools.length, k = min(2, floor(s)), winding = k === 2, p = clamp((s - k - .2) / (winding ? .7 : .6)), a = shapes[k], b = shapes[k + 1]
    const shown = i => i === k ? 1 - p : i === k + 1 ? p : 0
    // The thread winds up one piece after another. Before that they go in no order.
    const gone = i => ease(clamp(winding ? p * 2.6 - 1.6 * i / n : p * 1.5 - .5 * (i * 7 % n) / n))
    const swell = winding ? ease(clamp((p - .82) / .18)) : 0, sway = k ? 0 : 1
    ctx.clearRect(0, 0, W, H)
    ctx.lineCap = swell ? 'butt' : 'round'
    ctx.lineJoin = 'round'
    spots = tools.map((tool, i) => {
      const q = gone(i), to = winding ? [...ring.spot(i / n + t / TURN), ring.size, 0, 1] : b.at[i]
      const [x, y, size, turn, alpha] = a.at[i].map((v, j) => mix(v, to[j], q)), loose = sway * (1 - q)
      return {tool, i, size, alpha, x: x + sin(t * .5 + i * 1.7) * 5 * loose, y: y + cos(t * .4 + i * 2.3) * 5 * loose, turn: turn + sin(t * .3 + i) * .06 * loose}
    })
    const pieces = tools.map((_, i) => {
      const q = gone(i)
      return {i, q, u: (ring.cut(i) + ring.cut(i + 1)) / 2, line: a.line[i].map((v, j) => mix(v, b.line[i][j], q))}
    })
    const pull = ({i, q, u, line}) => {
      const mine = hot === i && s < 1.5, own = tools[i].thread || color.ink
      if (sway) stroke(line, 7 * (1 - p), color.paper)
      ctx.globalAlpha = mix(a.alpha, b.alpha, q) * (hot < 0 || s > 1.5 || mine ? 1 : .22)
      stroke(line, mix(mix(a.width, b.width, q), ring.band, swell) * (mine ? 2 : 1), mix(a.own, b.own, q) > .5 ? own : u < ring.behind ? color.behind : color.dye)
      ctx.globalAlpha = 1
    }
    const place = o => bead(o.tool.cell, o.x, o.y, o.size * (hot === o.i ? 1.25 : 1), o.turn, o.alpha)
    if (swell) {
      pieces.filter(o => o.u < ring.behind).forEach(pull)
      // The part behind stops just short of the part in front.
      for (const o of pieces) if (Math.abs(o.u - ring.cross) < .06) stroke(o.line, ring.band * 4 / 3 * swell, color.paper)
      pieces.filter(o => o.u >= ring.behind).forEach(pull)
    } else {
      pieces.forEach(pull)
      if (shown(1) > .98) jobs(t, pieces)
      if (shown(1)) center(shown(1) ** 3)
      if (shown(2)) hours(shown(2) ** 3, play)
    }
    spots.forEach(place)
    name(spots[hot])
    return shown(2) < .98
  }

  function center(alpha) {
    ctx.globalAlpha = alpha
    if (logo.naturalWidth) ctx.drawImage(logo, hub.x - hub.size / 2, hub.y - hub.size / 2, hub.size, hub.size)
    ctx.fillStyle = color.ink
    type(wide ? 15 : 12, 600)
    for (const label of hub.labels) ctx.fillText(...label)
    ctx.globalAlpha = 1
  }

  /* A job comes from whoever takes it, and goes on to whatever it needs. */
  function jobs(t, pieces) {
    const left = tools.findIndex(o => o.group === 3)
    for (let j = 0; j < 9; j++) {
      const at = t / 3.4 + j / 9, trip = floor(at), u = (at - trip) * 2, out = u > 1, pick = trip * 7 + j * 13
      const i = out ? left + pick % (tools.length - left) : pick % left, {line} = pieces[i]
      const f = ease(out ? 2 - u : u) * (POINTS - 1), m = 2 * min(POINTS - 2, floor(f)), q = f - m / 2
      dot(mix(line[m], line[m + 2], q), mix(line[m + 1], line[m + 3], q), wide ? 5 : 3.5, out ? color.dye : tools[i].thread || color.ink)
    }
  }

  function hours(alpha, play) {
    const {named, lanes, runs, kept, step, x0, base, start, stop, x, y} = time
    const until = mix(start, stop, play), thick = min(13, step * .56), done = kept.filter(c => c.at < until)
    for (const l of lanes) if (spots[l.tool].tool && lanes.find(o => o.tool === l.tool) !== l) bead(tools[l.tool].cell, x0 - (wide ? 38 : 20), l.middle, wide ? 40 : 30, 0, alpha)
    ctx.globalAlpha = alpha
    // From whoever wrote it, to whoever judged it, to the project.
    for (const c of kept) {
      c.runs.forEach((r, i) => {
        const to = c.runs[i + 1], at = to ? to.from : c.at
        if (at > until) return
        const u = x(r.to), v = y(r), w = x(at), z = to ? y(to) : base, m = max(12, (w - u) / 2)
        ctx.beginPath()
        ctx.moveTo(u, v)
        ctx.bezierCurveTo(u + m, v, w - m, z, w, z)
        ctx.lineWidth = 1.5
        ctx.strokeStyle = color.behind
        ctx.stroke()
      })
    }
    for (const r of runs) {
      if (r.from > until) continue
      const u = x(r.from), whole = r.landed && !r.froze, fill = r.judged ? color.behind : color.dye
      ctx.beginPath()
      ctx.roundRect(u, y(r) - thick / 2, max(thick, x(min(r.to, until)) - u), thick, thick / 2)
      ctx.fillStyle = whole ? fill : color.paper
      ctx.fill()
      ctx.strokeStyle = whole ? fill : r.froze ? color.ink : color.behind
      ctx.stroke()
    }
    for (const c of done) dot(x(c.at), base, thick * .55, color.ink)
    type(wide ? 14 : 11)
    ctx.fillStyle = color.soft
    ctx.strokeStyle = color.paper
    ctx.lineWidth = 5
    for (const [text, v] of [...named ? lanes.map(l => [l.name, l.y - 5]) : [], [done.length ? `${done.length} merged` : 'Merged', base - 12]]) {
      ctx.strokeText(text, x0, v)
      ctx.fillText(text, x0, v)
    }
    ctx.textAlign = 'center'
    for (const [words, at] of time.hours) ctx.fillText(words, at, base + 30)
    ctx.textAlign = 'left'
    ctx.globalAlpha = 1
  }

  function name(o) {
    if (!o || o.alpha < .5) return
    type(15, 600)
    const w = ctx.measureText(o.tool.name).width + 22, x = min(W - w - 6, max(6, o.x - w / 2)), y = o.y - o.size * .7 - 32
    ctx.beginPath()
    ctx.roundRect(x, y, w, 28, 8)
    ctx.fillStyle = color.ink
    ctx.fill()
    ctx.fillStyle = color.paper
    ctx.fillText(o.tool.name, x + 11, y + 19)
  }

  function point(e) {
    const r = canvas.getBoundingClientRect(), x = e.clientX - r.left, y = e.clientY - r.top
    const i = e.pointerType === 'mouse' ? spots.findIndex(o => o.alpha > .5 && hypot(o.x - x, o.y - y) < o.size / 2 + 4) : -1
    if (i !== hot && (wide || pinned)) {
      hot = i
      ask()
    }
  }

  const ask = () => { asked ||= requestAnimationFrame(draw) }
  const watch = new IntersectionObserver(list => {
    for (const {target, isIntersecting, intersectionRatio} of list) {
      seen[isIntersecting ? 'add' : 'delete'](target)
      if (isIntersecting) target.classList.add('seen')
      if (intersectionRatio > .3 && !pinned && !calm) began[pictures.indexOf(target)] ??= performance.now()
    }
    ask()
  }, {threshold: [0, .31]})
  // Whoever asked for less motion can still see it move.
  const play = document.createElement('button')
  play.className = 'button play'
  play.textContent = 'Show it moving'
  play.onclick = () => {
    calm = false
    play.remove()
    measure()
    for (const el of pictures) { // Each says once more that it is on the screen.
      watch.unobserve(el)
      watch.observe(el)
    }
  }

  const load = (image, src) => new Promise(done => { image.onload = image.onerror = done; image.src = src })
  async function start() {
    const files = Promise.all([load(logo, '/mark.svg'), load(sprite, '/logos.svg')])
    // The letters decide where there is room for the picture. It does not wait for them forever.
    await Promise.race([document.fonts.ready, new Promise(done => setTimeout(done, 1500))])
    if (calm) steps[0].append(play)
    paint()
    const size = new ResizeObserver(() => { measure(); ask() })
    for (const el of [canvas, ...all('.step > :not(details)')]) size.observe(el)
    watch.observe(canvas)
    addEventListener('scroll', () => { moved = performance.now(); if (wide || pinned) ask() }, {passive: true})
    root.addEventListener('pointermove', point)
    // Words that are not on the screen come there with the keyboard, too.
    root.addEventListener('focusin', e => {
      const k = steps.findIndex(el => el.contains(e.target))
      if (pinned && k > 0 && k !== part) scrollBy({top: steps[0].getBoundingClientRect().bottom - (.5 - k) * stride, behavior: 'instant'})
    })
    const again = () => { paint(); measure(); ask() }
    dark.addEventListener('change', again)
    still.addEventListener('change', () => { calm = still.matches; again() })
    await files // The marks come onto the beads when they are here.
    again()
  }
  start()
}

const canvas = one('.stage canvas')
if (canvas) story(canvas)

/* The mark has two reels. This draws the same thread round any number of them. */
const turns = one('.turns')
if (turns) {
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg')
  const paths = Object.fromEntries(['behind', 'gap', 'front'].map(name => {
    const path = document.createElementNS(svg.namespaceURI, 'path')
    path.setAttribute('class', name)
    path.setAttribute('pathLength', 1)
    svg.append(path)
    return [name, path]
  }))
  svg.setAttribute('aria-hidden', 'true')
  turns.prepend(svg)
  const draw = () => {
    const x = svg.clientWidth === 160 ? 58 : 38, r = x - 1
    const reels = all('img', turns).map(el => el.parentElement.offsetTop + el.offsetTop + el.offsetHeight / 2)
    const lean = i => Math.asin(min(1, 2 * r / (reels[i + 1] - reels[i])))
    // The side it passes on changes from one reel to the next.
    const strand = way => reels.map((y, i) => {
      const s = i % 2 ? -way : way, a = i && lean(i - 1), b = i < reels.length - 1 && lean(i)
      const from = i ? [x + s * r * cos(a), y - r * sin(a)] : [x, y - r], to = i < reels.length - 1 ? [x + s * r * cos(b), y + r * sin(b)] : [x, y + r]
      return `${i ? 'L' : 'M'}${from} A${r} ${r} 0 0 ${s > 0 ? 1 : 0} ${to}`
    }).join('')
    paths.behind.setAttribute('d', strand(1))
    for (const name of ['gap', 'front']) paths[name].setAttribute('d', strand(-1))
  }
  new ResizeObserver(draw).observe(turns)
}

/* A phone and a tablet have no app. Android says that it is Linux, and an iPad
   that it is a Mac. */
function system({userAgent, maxTouchPoints}) {
  const [name] = userAgent.match(/iPhone|Mac|Windows|Linux(?!; Android)/) ?? []
  return name === 'iPhone' || name === 'Mac' && maxTouchPoints > 1 ? undefined : name
}

/* The visitor's own system is chosen, and the button at the top gives its file.
   Some browsers also tell the processor. The others get the common one. */
async function get(part) {
  const name = system(navigator)
  if (!name) return
  const choice = one(`[value="${name}"]`, part), hero = one('#download')
  choice.checked = true
  const files = one(`[data-system="${name}"] .files`, part), show = () => { hero.href = one('.button', files).href }
  hero.replaceChildren(one('.mark', choice.parentNode).cloneNode(), one('.button b', files).textContent)
  hero.onclick = () => part.scrollIntoView() // What happens at the first start is told there.
  show()
  const {architecture} = await navigator.userAgentData?.getHighEntropyValues(['architecture']) ?? {}
  const link = one(`[data-chip="${architecture}"]`, files)
  if (!link) return
  for (const el of all('a', files)) el.classList.toggle('button', el === link)
  files.prepend(link)
  show()
}
if (one('#get')) get(one('#get'))

for (const box of all('.copy')) {
  const text = () => one('code', box).textContent, add = (name, act) => {
    const button = document.createElement('button')
    button.className = 'button'
    button.textContent = name
    button.onclick = () => act(button)
    box.append(button)
  }
  add('Copy', async button => {
    await navigator.clipboard.writeText(text())
    button.textContent = 'Copied'
    setTimeout(() => { button.textContent = 'Copy' }, 1600)
  })
  // On a phone, an agent is one more app that takes a text.
  if ('send' in box.dataset && navigator.share && navigator.maxTouchPoints) add('Send', () => navigator.share({text: text()}).catch(() => {}))
}
