'use strict'
const {PI, cos, sin, min, max, hypot, floor} = Math
const clamp = v => min(1, max(0, v))
const ease = v => v * v * (3 - 2 * v)
const mix = (a, b, p) => a + (b - a) * p
// Safari 15 has no round corners. Everything else of the picture works there.
CanvasRenderingContext2D.prototype.roundRect ??= function (...box) { this.rect(...box.slice(0, 4)) }

/* The story of the front page. One picture, four shapes: a tangle, a map, a night and a
   loop. Every tool keeps its bead and its piece of thread from one shape to the next.
   On a wide window the picture stays and the words pass beside it. On a phone the picture follows the thumb. */
function story(canvas) {
  const root = one('.story'), steps = all('.step'), holes = all('.hole'), marks = all('[data-mark]')
  const still = matchMedia('(prefers-reduced-motion: reduce)'), dark = matchMedia('(prefers-color-scheme: dark)'), small = matchMedia('(max-width: 900px)')
  const portrait = matchMedia('(orientation:portrait)')
  const header=one('.top'),track=one('.track'),stage=one('.stage')
  const POINTS = 24, CELL = 128, ROW = 8
  const sprite = new Image(), logo = new Image(), beads = document.createElement('canvas')
  let films = [], fresh = [], ctx = canvas.getContext('2d'), W, H, wide, whole, color, tools, groups, spots = [], hot = -1, asked = 0, seed
  let calm = still.matches, mapVisible = false, continuous = false
  const seen = new Set()
  const caption=document.createElement('div'), title=document.createElement('h2'), copy=document.createElement('p')
  caption.className='stage-caption'; caption.hidden=true; caption.append(title,copy); canvas.after(caption)
  const scene=document.createElement('div');scene.className='stage-visual';scene.style.display='contents';canvas.before(scene);scene.append(canvas)
  let fullStage=0,fullRail=0,fullScene=0,fullCard=0
  Object.assign(caption.style,{padding:'0 20px 12px',background:'var(--paper)'})
  Object.assign(title.style,{fontSize:'clamp(26px,7.1vw,36px)',lineHeight:'1.08',marginBottom:'8px'})
  Object.assign(copy.style,{fontSize:'clamp(16px,4.25vw,19px)',lineHeight:'1.4'})
  const wash=document.createElement('div'), leaving=document.createElement('div')
  const oldTitle=title.cloneNode(false), oldCopy=copy.cloneNode(false)
  wash.className='caption-wash';leaving.className='caption-flight';leaving.setAttribute('aria-hidden','true')
  Object.assign(wash.style,{position:'absolute',inset:'0',borderRadius:'inherit',background:'var(--wash)',pointerEvents:'none'})
  Object.assign(leaving.style,{position:'absolute',inset:'18px 14px',display:'none',alignContent:'center',pointerEvents:'none'})
  for(const line of [title,copy])line.style.position='relative'
  leaving.append(oldTitle,oldCopy);caption.prepend(wash);caption.append(leaving)
  let flightKey='', incoming=[], outgoing=[]
  const words=steps.map(step=>[one('h1,h2',step),one('p',step)])
  const mapDetails=one('details',steps[1]), nightDetails=one('details',steps[2])
  const evidence=[...all(':scope > p',steps[2]).slice(1),one('.key',steps[2])]
  const detailsTitle=document.createElement('h3')
  detailsTitle.textContent='Story details';detailsTitle.hidden=true
  Object.assign(detailsTitle.style,{fontSize:'21px',margin:'0 0 8px'})
  mapDetails.before(detailsTitle)
  let compact=false, compactExtra=0
  function compactChapters(active) {
    if (compact===active) return
    const before=root.getBoundingClientRect().height, focus=document.activeElement
    // Keep the real, accessible narrative once in the DOM. Active mobile
    // readers already saw its visual captions; the evidence remains at hand.
    for (const row of words.slice(1)) for (const el of row)
      Object.assign(el.style,{position:active?'absolute':'',width:active?'1px':'',height:active?'1px':'',overflow:active?'hidden':'',clipPath:active?'inset(50%)':'',whiteSpace:active?'nowrap':'',margin:active?'0':''})
    detailsTitle.hidden=!active
    for (const [i,step] of steps.slice(1).entries()) step.style.marginTop=active?`${[24,8,0][i]}px`:''
    for (const details of [mapDetails,nightDetails]) {
      const summary=one('summary',details)
      Object.assign(summary.style,{margin:active?'0':'',padding:active?'12px 14px':'',border:active?'1px solid var(--line)':'',borderRadius:active?'12px':'',background:active?'var(--wash)':'',color:active?'var(--ink)':''})
    }
    const destination=active?one('.wide',nightDetails):nightDetails
    destination.before(...evidence)
    for (const el of evidence) el.style.margin=active?'12px 0':''
    if (focus!==document.activeElement && evidence.some(el=>el.contains(focus))) focus.focus({preventScroll:true})
    compact=active
    compactExtra=active?before-root.getBoundingClientRect().height:0
  }

  function writeWords(line,original) {
    line.replaceChildren()
    for (const token of original.textContent.match(/\S+|\s+/g)??[]) {
      if (/^\s+$/.test(token)) line.append(token)
      else {
        const word=document.createElement('span')
        word.style.display='inline-block'
        word.textContent=token
        line.append(word)
      }
    }
  }
  function captionWords(heading,body) {
    writeWords(title,heading);writeWords(copy,body)
  }
  function flightGeometry(lines) {
    const card=caption.getBoundingClientRect()
    return lines.flatMap((line,i)=>[...line.children].map((word,j,all)=>{
      const r=word.getBoundingClientRect()
      return {word,top:r.top-card.top,bottom:r.bottom-card.top,delay:(i ? .045 : 0)+.11*j/max(1,all.length-1)}
    }))
  }
  function flyCaption(s) {
    const whole=floor(s), fraction=s-whole, flying=whole<3&&fraction>.22&&fraction<.82
    const chapter=flying?whole+1:Math.round(s), key=flying?`flight-${whole}`:`still-${chapter}`
    if(flightKey!==key) {
      captionWords(...words[chapter])
      leaving.style.display=flying?'grid':'none'
      if(flying) {
        writeWords(oldTitle,words[whole][0]);writeWords(oldCopy,words[whole][1])
        incoming=flightGeometry([title,copy]);outgoing=flightGeometry([oldTitle,oldCopy])
      }
      flightKey=key
    }
    if(!flying) {wash.style.opacity=1;return}
    // Two visual-only layers, never a second spoken caption. The old words
    // fly into the diagram, then new words rise into their place. The
    // separation check dissolves a trailing word before it can lap a new one.
    const p=clamp((fraction-.22)/.60), box=caption.getBoundingClientRect()
    const stageBottom=stage.getBoundingClientRect().bottom, headerBottom=header.getBoundingClientRect().bottom
    const rise=min(135,scene.clientHeight*.48)
    wash.style.opacity=1-.85*sin(PI*p)
    let first=Infinity
    for(const item of incoming) {
      const q=ease(clamp((p-.45-item.delay)/.395))
      const down=min(40,max(0,stageBottom-box.top-item.bottom-4))*(1-q)
      item.word.style.opacity=q
      item.word.style.transform=`translateY(${down}px)`
      if(q>.06)first=min(first,item.top+down)
    }
    for(const item of outgoing) {
      const q=clamp((p-item.delay)/.68), lift=ease(q)
      const up=min(rise,max(0,box.top+item.top-headerBottom-8))*lift
      const fade=1-ease(clamp((q-.35)/.65)), apart=clamp((first-item.bottom+up-4)/12)
      item.word.style.opacity=fade*apart
      item.word.style.transform=`translateY(${-up}px)`
    }
  }

  function closeTheLoop(s) {
    // The graph needs its tall drawing, but the horizontal loop does not.
    // Crop only its already-empty outer space once the winding has finished.
    // Shrink rail and sticky stage together so the scrub travel stays constant
    // and the evidence cards naturally enter while the final loop is visible.
    const compact=ease(clamp((s-2.75)/.25))
    const trim=compact*max(0,fullScene-min(fullScene,canvas.clientWidth*.66))
    const slack=ease(clamp((s-2.6)/.4))*max(0,fullStage-fullScene-fullCard-24)
    stage.style.height=`${fullStage-trim-slack}px`
    track.style.height=`${fullRail-trim-slack}px`
    scene.style.height=`${fullScene-trim}px`
    canvas.style.top=`${-trim/2}px`
  }


  const random = () => (seed = seed * 16807 % 2147483647) / 2147483647
  const thread = at => Float64Array.from({length: POINTS * 2}, (_, j) => at((j >> 1) / (POINTS - 1))[j & 1])
  const type = (size, weight = 500) => { ctx.font = `${weight} ${size}px system-ui, sans-serif` }

  /* Paint a few beads at a time. Keep the last picture on screen until all marks are ready. */
  let round = 0, painted = 0, marksReady = false
  async function paint() {
    const style = getComputedStyle(document.documentElement), turn = ++round
    color = Object.fromEntries(['paper', 'ink', 'soft', 'line', 'dye', 'behind', 'bead'].map(n => [n, style.getPropertyValue('--' + n).trim()]))
    beads.width = ROW * CELL
    beads.height = Math.ceil(marks.length / ROW) * CELL
    const c = beads.getContext('2d'), cell = document.createElement('canvas'), m = cell.getContext('2d')
    // The story has a dedicated, palette-optimized raster sheet. The ordinary logos below use
    // SVG fragment views; never decode or crop that shared vector resource here.
    const s = 64, loaded = sprite.complete && sprite.naturalWidth === ROW * s &&
      sprite.naturalHeight === Math.ceil(marks.length / ROW) * s
    cell.width = cell.height = CELL
    const place = i => [i % ROW, floor(i / ROW)]
    marks.forEach((_, i) => {
      const [x, y] = place(i)
      c.beginPath()
      c.arc((x + .5) * CELL, (y + .5) * CELL, CELL / 2 - 3, 0, 2 * PI)
      c.fillStyle = color.bead
      c.fill()
      c.lineWidth = 2.5
      c.strokeStyle = color.line
      c.stroke()
    })
    for (let i = 0; loaded && i < marks.length; i++) {
      const [x, y] = place(i)
      m.globalCompositeOperation = 'source-over'
      m.clearRect(0, 0, CELL, CELL)
      m.drawImage(sprite, x * s, y * s, s, s, 30, 30, CELL - 60, CELL - 60)
      if (!marks[i].dataset.thread) { // A mark without a color of its own takes the ink.
        m.globalCompositeOperation = 'source-in'
        m.fillStyle = color.ink
        m.fillRect(0, 0, CELL, CELL)
      }
      c.drawImage(cell, x * CELL, y * CELL)
      if (i % 4 < 3) continue
      await new Promise(requestAnimationFrame)
      if (turn !== round) return
    }
    marksReady = loaded
    painted = turn
    measure()
  }

  function measure() {
    const size = el => [W, H] = [el.clientWidth, el.clientHeight]
    wide = !small.matches
    steps[1].parentElement.classList.toggle('moving', still.matches && !calm)
    seed = 11
    continuous = !wide && portrait.matches && !still.matches
    root.classList.toggle('continuous', continuous)
    if (!continuous) compactChapters(false)
    caption.hidden=!continuous
    // The pinned visual gets its own scroll lane after the hero. The real
    // chapter controls remain in normal document flow, below that lane.
    Object.assign(header.style,{position:continuous?'fixed':'',background:continuous?'var(--paper)':'',paddingTop:continuous?'max(12px,env(safe-area-inset-top))':'',paddingBottom:continuous?'12px':''})
    const top=header.getBoundingClientRect().height, view=CSS.supports('height','100dvh')?'100dvh':'100svh'
    document.documentElement.style.scrollPaddingTop=continuous?`${top}px`:''
    document.documentElement.style.overflowAnchor=continuous?'none':''
    for (const [i,hole] of holes.entries()) hole.style.display=continuous&&i?'none':''
    one('.pin').style.setProperty('--tail',continuous?'0px':'')
    Object.assign(track.style,{display:continuous?'block':'',position:continuous?'relative':'',inset:continuous?'auto':'',height:continuous?'calc(246svh + 42px)':'',pointerEvents:continuous?'none':'',overflowAnchor:continuous?'none':''})
    compactChapters(continuous)
    if (continuous) track.style.height=`calc(246svh + ${42+compactExtra}px)`
    Object.assign(stage.style,{top:continuous?`${top}px`:'',height:continuous?`calc(${view} - ${top}px)`:'',display:continuous?'flex':'',flexDirection:continuous?'column':'',justifyContent:continuous?'center':'',background:continuous?'var(--paper)':'',overflow:continuous?'visible':''})
    Object.assign(scene.style,{display:continuous?'block':'contents',position:continuous?'relative':'',overflow:continuous?'hidden':'',width:continuous?'100%':'',height:'',zIndex:continuous?'1':''})
    Object.assign(canvas.style,{position:continuous?'absolute':'',top:continuous?'0':'',height:continuous?`min(54svh,calc(${view} - ${top+150}px))`:'',flexShrink:continuous?'0':''})
    Object.assign(caption.style,{textAlign:continuous?'center':'',position:continuous?'relative':'',zIndex:continuous?'0':'',background:continuous?'transparent':'var(--paper)',margin:continuous?'0 12px 8px':'',padding:continuous?'18px 14px':'0 20px 12px',borderRadius:continuous?'22px':'',minHeight:'',display:continuous?'grid':'',alignContent:continuous?'center':'',overflow:continuous?'visible':''})
    flightKey='';leaving.style.display='none';wash.style.opacity=1
    if (continuous) {
      // Reserve the tallest chapter once, so a text change cannot move the
      // picture under the reader's eyes at the crossing.
      let tallest=0
      for (const [heading,body] of words) {
        captionWords(heading,body)
        tallest=max(tallest,Math.ceil(caption.getBoundingClientRect().height))
      }
      caption.style.minHeight=`${tallest}px`
      const [heading,body]=words[Math.round(phoneWhere()??0)]
      captionWords(heading,body)
      canvas.style.height=`min(54svh,${max(1,stage.clientHeight-tallest-20)}px)`
      fullStage=stage.clientHeight;fullRail=track.clientHeight;fullScene=canvas.clientHeight;fullCard=tallest
      scene.style.height=`${fullScene}px`
      size(canvas)
      const box = {x:16,y:8,w:W-32,h:H-16}
      tell(box)
      films = [{el:canvas,W,H,tools,shapes:[tangle(box),map(box),night(box),loop(box)]}]
      const phase=phoneWhere()??3
      closeTheLoop(phase);flyCaption(phase)
      if (marksReady) {
        const hole=holes[0]
        size(hole)
        const box={x:16,y:8,w:W-32,h:H-16}
        tell(box)
        films.push({el:one('canvas',hole)??document.createElement('canvas'),hole,W,H,tools,shapes:[tangle(box),loop(box)]})
      }
    } else if (wide) {
      size(canvas)
      const left = max(...steps.slice(1).map(s => s.getBoundingClientRect().left + 480)) + 46, box = {x: left, y: 96, w: W - left - 48, h: H - 140}
      tell(box)
      const x = max(left, steps[0].getBoundingClientRect().right + 24)
      const opening = {...box, x, w: W - x - 48}
      films = [{el: canvas, W, H, tools, shapes: [tangle(opening), map(opening), night(box), loop(box)]}]
    } else films = holes.map((hole, k) => {
      size(hole)
      const box = {x: 16, y: 8, w: W - 32, h: H - 16}
      tell(box)
      return {el: one('canvas', hole) ?? document.createElement('canvas'), hole, W, H, tools,
        shapes: k === 1 ? [loop(box), map(box)] : k === 2 ? [map(box), night(box)] : [k ? night(box) : tangle(), loop(box)]}
    })
    placePictures()
    fresh = [...films]
    ask()
  }

  function placePictures() {
    for (const film of films) if (film.hole) {
      if (film.hole === holes[1] && !calm) {
        const step = steps[1], track = step.parentElement.getBoundingClientRect()
        film.top = track.top + scrollY - parseFloat(getComputedStyle(step).top)
        film.travel = track.height - step.getBoundingClientRect().height
      } else film.top = film.hole.getBoundingClientRect().top + scrollY
    }
  }
  const mapAt = film => film.travel > 0 ? clamp((scrollY - film.top) / film.travel) : 1
  const progressAt = film => film.hole === holes[0] ? 1 : film.hole === holes[1] ? mapAt(film) :
    clamp((scrollY + innerHeight - film.top) / (innerHeight * .75))

  function fit(film) {
    const {el, hole, W, H} = film, dpr = min(2, devicePixelRatio || 1)
    el.addEventListener('contextrestored', restorePicture)
    el.width = W * dpr
    el.height = H * dpr
    el.getContext('2d').setTransform(dpr, 0, 0, dpr, 0, 0)
    if (!hole) return
    const progress = calm ? 1 : progressAt(film)
    show(film, progress, 0, film === films[2] ? progress : 1)
    if (el.isConnected) return
    hole.append(el)
    hole.classList.add('live')
    watch.observe(el)
  }

  function tell(box) {
    whole = wide || min(box.w, box.h) > 600
    groups = all('.tools section').map(el => {
      const mine = all('[data-mark]', el)
      return {name: one('h3', el).textContent.split(wide ? '\n' : ' and ')[0], mine: whole ? mine : mine.slice(0, mine.length / 2)}
    })
    tools = groups.flatMap((g, group) => g.mine.map(el => (
      {name: el.textContent, mark: el.dataset.mark, thread: el.dataset.thread, cell: marks.indexOf(el), group})))
  }

  function tangle({x, y, w, h} = {x: 0, y: 0, w: W, h: H}) {
    const size = whole ? 50 : 38, pad = whole ? 38 : 30, at = []
    const pick = span => span / 2 + (random() - .5) * max(0, span - 2 * pad)
    while (at.length < tools.length) {
      let best, far = -1
      for (let t = 0; t < 6; t++) {
        const p = [x + pick(w), y + pick(h)]
        const near = min(1e4, ...at.map(q => hypot(p[0] - q[0], p[1] - q[1])))
        if (near > far) [best, far] = [p, near]
      }
      at.push(best)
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
    const hold = (u, v) => [max(x + 8, min(x + w - 8, u)), max(y + 8, min(y + h - 8, v))]
    return {
      kind: 'tangle',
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
    const hub = {x: box.x + box.w / 2, y: box.y + box.h / 2, size: cell * (wide ? 2 : 1.6), labels: []}
    const [u0, v0] = turn(hub.x, hub.y), reach = wide ? box.w / 2 : min(box.h / 2 - label, cell * (deep + 5)), near = reach - deep * cell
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
    return {kind: 'map', hub, at, line, width: 2, alpha: .8, own: 1}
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
    if (!wide && (continuous || box.h > box.w)) return nightDown(box, lanes, runs, kept)
    // On a phone in landscape everything is closer together.
    const top = box.y, room = box.h, foot = wide ? 40 : 26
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
    const time = {named: head > 9, lanes, runs, kept, hours, step, x0, base, start, stop, x, y: r => r.lane.y + (r.row + .5) * step}
    return {
      kind: 'night', time,
      at: tools.map((_, i) => {
        const lane = lanes.find(l => l.tool === i)
        return lane ? [box.x + 20, lane.middle, wide ? 40 : 30, 0, 1] : [mix(x0, x1, (i + .5) / tools.length), rails[i % rails.length], 6, 0, 0]
      }),
      line: tools.map((_, i) => thread(t => [mix(x0, x1, t), rails[i % rails.length]])),
      width: 1, alpha: .09, own: 0,
    }
  }

  // In portrait, time runs down the screen. The same recorded runs and landings
  // become a vertical thread with a rail for each agent and the project itself.
  function nightDown(box, lanes, runs, kept) {
    const top = box.y + 82, bottom = box.y + box.h - 8, left = box.x + 38, merge = box.x + box.w - 17
    const start = min(...runs.map(r => r.from)) - 3e5
    const stop = max(...runs.map(r => r.to), ...kept.map(c => c.at)) + 1e5
    const y = t => mix(top, bottom, (t - start) / (stop - start)), stride = (merge - left - 18) / lanes.length
    for (const [i, l] of lanes.entries()) {
      l.left = left + i * stride
      l.middle = l.left + stride / 2
      l.step = stride / (l.rows.length + 1)
    }
    // A phone turned sideways can leave less room than in portrait. Keep
    // names under their badges, using the space over the clock when needed.
    const labelSize = min(13, max(11, floor(stride / 4)))
    type(labelSize, 600)
    let edge = merge - 14
    for (let i = lanes.length - 1; i >= 0; i--) {
      const lane = lanes[i], [main, other] = lane.name.split(' on ')
      const half = ctx.measureText(main).width / 2
      lane.label = {main, other: other?.replace('another ', 'other '), x: min(lane.middle, edge - half)}
      edge = lane.label.x - half - 6
    }
    const x = r => r.lane.left + (r.row + 1) * r.lane.step
    // Where several actual landings are close in time, move their dots sideways,
    // never down the clock. Each landing still has its own exact vertical time.
    const columns = Array(5).fill(-Infinity), offsets = [0, -6, 6, -12, 12]
    for (const c of [...kept].sort((a, b) => a.at - b.at)) {
      const at = y(c.at), free = columns.findIndex(last => at - last >= 6)
      const i = free < 0 ? columns.indexOf(min(...columns)) : free
      columns[i] = at
      c.x = merge + offsets[i]
    }
    const hours = []
    for (let h = Math.ceil(start / 18e5) * 18e5; h < stop; h += 18e5) {
      hours.push([h, y(h)])
    }
    const rails = [...lanes.flatMap(l => l.rows.map((_, row) => l.left + (row + 1) * l.step)), merge]
    return {kind: 'night', time: {down: true, box, lanes, labelSize, runs, kept, top, bottom, merge, start, stop, hours, x, y},
      at: tools.map((_, i) => {
        const lane = lanes.find(l => l.tool === i)
        return lane ? [lane.middle, box.y + 32, 30, 0, 1] : [rails[i % rails.length], top, 6, 0, 0]
      }),
      line: tools.map((_, i) => thread(t => [rails[i % rails.length], mix(top, bottom, t)])),
      width: 1, alpha: .09, own: 0,
    }
  }

  /* The thread round two reels, as in the name, starting with the part behind. */
  function loop(box) {
    const upright = !wide && !continuous && box.h > box.w, long = upright ? min(box.h, box.w * 1.9) : min(box.w, box.h * 1.9)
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
    const ring = {spot, cut, behind, size, band: size * 1.7, cross}
    return {
      kind: 'loop', ring, // Two points longer than its share, and the part behind at both ends, so that no seam shows.
      line: tools.map((_, i) => thread(t => at(mix(i ? cut(i) : -2 / total, min(.99999, cut(i + 1) + 2 / total), t)))),
      width: 3, alpha: 1, own: 0,
    }
  }

  /* Where the page is: the number of a shape, and how far on to the next. */
  function where() {
    const regions = steps.map(el => el.getBoundingClientRect())
    if (regions[3].bottom <= 0) return null
    const away = regions.map(r => r.top + min(r.height, innerHeight) / 2 - innerHeight / 2)
    if (away[1] > 0) return clamp(1 - away[1] / innerHeight)
    if (away[2] > 0) return 1 + clamp(1 - away[2] / innerHeight)
    return 2 + clamp(-away[2] / (away[3] - away[2]))
  }

  function phoneWhere() {
    if (root.getBoundingClientRect().bottom <= 0) return null
    const {top,bottom,height}=track.getBoundingClientRect(), head=header.getBoundingClientRect().bottom
    if (bottom<=head) return null
    return 3*clamp((head-top)/max(1,fullRail-fullStage||height-stage.clientHeight))
  }

  function trace(line) {
    ctx.beginPath()
    ctx.moveTo(line[0], line[1])
    for (let j = 2; j < line.length - 2; j += 2) ctx.quadraticCurveTo(line[j], line[j + 1], (line[j] + line[j + 2]) / 2, (line[j + 1] + line[j + 3]) / 2)
    ctx.lineTo(line[line.length - 2], line[line.length - 1])
  }

  function stroke(width, style) {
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
    if (painted !== round) return
    if (fresh.length) fit(fresh.shift()) // One for each frame, because a phone is slow.
    let alive = fresh.length > 0
    const hero = continuous && films[1]
    if (hero && !fresh.includes(hero) && seen.has(hero.el)) {
      show(hero,1,now/1000,1)
      alive=true
    }
    if (wide || continuous) {
      const position = continuous ? phoneWhere() : where()
      if (position === null) return
      const s = calm ? max(1, Math.round(position)) : position
      if (continuous && films[0].at!==s) {
        caption.hidden=false
        closeTheLoop(s)
        flyCaption(s)
      }
      const film=films[0]
      if (!continuous || film.at!==s || seen.has(canvas)) {
        alive = show(film, s, calm ? 0 : now / 1000, clamp((s - 1.55) / .42)) && !calm && seen.has(canvas) || alive
        film.at=s
      }
      if (!root.classList.contains('ready')) root.classList.add('ready')
    } else if (!calm) {
      for (const film of films) {
        if (fresh.includes(film) || !seen.has(film.el)) continue
        const progress = progressAt(film)
        const play = film === films[2] ? progress : 1
        if (progress !== film.at || (film === films[1] ? mapVisible : progress === 1))
          alive = show(film, progress, now / 1000, play) || alive
        film.at = progress
      }
    }
    if (alive) ask()
  }

  /* Draws the way from one shape to the next, and says whether something in it moves by itself. */
  function show(film, s, t, play) {
    // On a tablet the map can fit twice as many marks as the shorter loop.
    ;({W, H, tools} = film)
    const n = tools.length, k = min(film.shapes.length - 2, floor(s))
    let [a, b] = film.shapes.slice(k, k + 2), p = s - k - .2
    const apart = a.kind === 'loop', winding = apart || b.kind === 'loop'
    p = clamp(p / (winding ? continuous && film.el===canvas && b.kind==='loop' ? .55 : .7 : .6))
    if (apart) [a, b, p] = [b, a, 1 - p] // It unwinds as it was wound.
    ctx = film.el.getContext('2d')
    const {hub, time, ring} = {...a, ...b}, loose = a.kind === 'tangle'
    const shown = kind => kind === a.kind ? 1 - p : kind === b.kind ? p : 0
    // The thread winds up one piece after another. Before that they go in no order.
    const gone = i => ease(clamp(winding ? p * 2.6 - 1.6 * i / n : p * 1.5 - .5 * (i * 7 % n) / n))
    const swell = winding ? ease(clamp((p - .82) / .18)) : 0, near = !winding && shown('night') < .5
    ctx.clearRect(0, 0, W, H)
    ctx.lineCap = swell ? 'butt' : 'round'
    ctx.lineJoin = 'round'
    spots = tools.map((tool, i) => {
      const q = gone(i), to = winding ? [...ring.spot(i / n + t / (wide ? 110 : 60)), ring.size, 0, 1] : b.at[i], free = loose ? 1 - q : 0
      const [x, y, size, turn, alpha] = a.at[i].map((v, j) => mix(v, to[j], q))
      return {tool, i, size, alpha, x: x + sin(t * .5 + i * 1.7) * 5 * free, y: y + cos(t * .4 + i * 2.3) * 5 * free, turn: turn + sin(t * .3 + i) * .06 * free}
    })
    const pieces = tools.map((_, i) => {
      const q = gone(i)
      const line = q === 0 ? a.line[i] : q === 1 ? b.line[i] : a.line[i].map((v, j) => mix(v, b.line[i][j], q))
      return {i, q, u: winding ? (ring.cut(i) + ring.cut(i + 1)) / 2 : 0, line}
    })
    const pull = ({i, q, u, line}) => {
      const mine = hot === i && near, own = tools[i].thread || color.ink
      trace(line) // The gap and the thread follow the same path.
      if (loose && p < 1) stroke(7 * (1 - p), color.paper)
      ctx.globalAlpha = mix(a.alpha, b.alpha, q) * (hot < 0 || !near || mine ? 1 : .22)
      stroke(mix(mix(a.width, b.width, q), winding ? ring.band : 0, swell) * (mine ? 2 : 1), mix(a.own, b.own, q) > .5 ? own : winding && u < ring.behind ? color.behind : color.dye)
      ctx.globalAlpha = 1
    }
    const place = o => bead(o.tool.cell, o.x, o.y, o.size * (hot === o.i ? 1.25 : 1), o.turn, o.alpha)
    if (swell) {
      pieces.filter(o => o.u < ring.behind).forEach(pull)
      // The part behind stops just short of the part in front.
      for (const o of pieces) if (Math.abs(o.u - ring.cross) < .06) {
        trace(o.line)
        stroke(ring.band * 4 / 3 * swell, color.paper)
      }
      pieces.filter(o => o.u >= ring.behind).forEach(pull)
    } else {
      pieces.forEach(pull)
      if (shown('map') > .98) jobs(t, pieces)
      const label = v => continuous ? clamp((v-.5)*2) : v
      if (label(shown('map'))) center(hub, label(shown('map')) ** 3)
      if (label(shown('night'))) hours(time, label(shown('night')) ** 3, play)
    }
    spots.forEach(place)
    name(spots[hot])
    return shown('night') < .98
  }

  // On the small pinned drawing the geometry morphs; text appears only when
  // its own shape has settled enough to be readable. Never ghost two labels.
  function labelText(...args) {
    const alpha=ctx.globalAlpha
    if (continuous && alpha<.65) return
    if (continuous) ctx.globalAlpha=1
    ctx.fillText(...args)
    ctx.globalAlpha=alpha
  }

  function center(hub, alpha) {
    ctx.globalAlpha = alpha
    if (logo.naturalWidth) ctx.drawImage(logo, hub.x - hub.size / 2, hub.y - hub.size / 2, hub.size, hub.size)
    ctx.fillStyle = color.ink
    type(wide ? 15 : 12, 600)
    for (const label of hub.labels) labelText(...label)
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

  function hours({hours: clock, ...time}, alpha, play) {
    if (time.down) return hoursDown(clock, time, alpha, play)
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
    for (const [words, at] of clock) ctx.fillText(words, at, base + 30)
    ctx.textAlign = 'left'
    ctx.globalAlpha = 1
  }

  function hoursDown(clock, {box, lanes, labelSize, runs, kept, top, bottom, merge, start, stop, x, y}, alpha, play) {
    const until = mix(start, stop, play), done = kept.filter(c => c.at < until)
    ctx.globalAlpha = alpha
    const line = (a, b, c, d, color, width = 1) => {
      ctx.beginPath()
      ctx.moveTo(a, b)
      ctx.lineTo(c, d)
      ctx.strokeStyle = color
      ctx.lineWidth = width
      ctx.stroke()
    }
    // The clock and vertical rails are independent of animation.
    ctx.fillStyle = color.soft
    type(11)
    for (const [h, at] of clock) {
      line(box.x + 34, at, merge + 13, at, color.line)
      labelText(`${floor(h / 36e5) % 12 || 12}:${h % 36e5 ? '30' : '00'}`, box.x, at - 2)
      labelText(h / 36e5 % 24 < 12 ? 'AM' : 'PM', box.x, at + 10)
    }
    for (const l of lanes) for (let row = 0; row < l.rows.length; row++) {
      const u = l.left + (row + 1) * l.step
      line(u, top, u, bottom, color.line)
    }
    line(merge, top, merge, bottom, color.behind, 1.5)
    for (const c of kept) c.runs.forEach((r, i) => {
      const to = c.runs[i + 1], at = to ? to.from : c.at
      if (at > until) return
      const u = x(r), v = y(r.to), w = to ? x(to) : c.x, z = y(at), m = max(8, (z - v) / 2)
      ctx.beginPath()
      ctx.moveTo(u, v)
      ctx.bezierCurveTo(u, v + m, w, z - m, w, z)
      ctx.lineWidth = 1.2
      ctx.strokeStyle = color.behind
      ctx.stroke()
    })
    for (const r of runs) {
      if (r.from > until) continue
      const thick = min(9, r.lane.step * .58), u = x(r), v = y(r.from)
      const whole = r.landed && !r.froze, fill = r.judged ? color.behind : color.dye
      ctx.beginPath()
      ctx.roundRect(u - thick / 2, v, thick, max(thick, y(min(r.to, until)) - v), thick / 2)
      ctx.fillStyle = whole ? fill : color.paper
      ctx.fill()
      ctx.strokeStyle = whole ? fill : r.froze ? color.ink : color.behind
      ctx.stroke()
    }
    for (const c of done) dot(c.x, y(c.at), 2.6, color.ink)
    // The duplicate Devin lane keeps its own badge and name, just as on desktop.
    for (const l of lanes) if (tools[l.tool] && lanes.find(o => o.tool === l.tool) !== l) bead(tools[l.tool].cell, l.middle, box.y + 32, 30, 0, alpha)
    ctx.fillStyle = color.ink
    type(14, 600)
    labelText('Spool graph', box.x, box.y + 12)
    if (logo.naturalWidth) ctx.drawImage(logo, merge - 14, box.y + 18, 28, 28)
    ctx.textAlign = 'center'
    type(labelSize, 600)
    for (const {label} of lanes) {
      labelText(label.main, label.x, box.y + 60)
      if (label.other) labelText(label.other, label.x, box.y + 75)
    }
    labelText(String(done.length), merge, box.y + 60)
    labelText('merged', merge, box.y + 75)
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
    if (i !== hot) {
      hot = i
      ask()
    }
  }

  const ask = () => { asked ||= requestAnimationFrame(draw) }
  const watch = new IntersectionObserver(list => {
    for (const {target, isIntersecting, intersectionRatio} of list) {
      if (target.parentElement === holes[1]) mapVisible = intersectionRatio >= .75
      seen[isIntersecting ? 'add' : 'delete'](target)
      if (isIntersecting) target.classList.add('seen')
    }
    ask()
  }, {threshold: [0, .75]})
  // Whoever asked for less motion can still see it move.
  const play = document.createElement('button')
  play.className = 'button play'
  Object.assign(play.style,{alignSelf:'start',border:'1.5px solid var(--line)',background:'var(--paper)',color:'var(--dye)'})
  play.textContent = 'Show it moving'
  play.onclick = () => {
    calm = false
    play.remove()
    wind()
    measure()
  }

  /* Further down, the thread of the mark goes round more than two reels, and is wound by the page. */
  const turns = one('.turns')
  let length = [0, 1]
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
  const lay = () => {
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
    const {top, height} = turns.getBoundingClientRect()
    length = [top + scrollY, height]
    placePictures()
    wind()
  }
  const wind = () => turns.style.setProperty('--wound', calm ? 1 : clamp((scrollY + innerHeight * .7 - length[0]) / length[1]))
  // Opening the receipt or enlarging the fleet map can move the thread without resizing it.
  const positions = new ResizeObserver(lay)
  positions.observe(turns)
  positions.observe(one('main'))

  // A backing canvas may lose its pixels while hidden or when the browser
  // restores its drawing context. Rebuild the shared atlas and visible films
  // together, once per frame, rather than copying the old pixels again.
  let restoreFrame = 0
  function restorePicture() {
    if (document.hidden || restoreFrame) return
    restoreFrame = requestAnimationFrame(() => {
      restoreFrame = 0
      if (!document.hidden) paint()
    })
  }

  const load = (image, src) => new Promise(done => { image.onload = image.onerror = done; image.src = src })
  async function begin() {
    const files = Promise.all([load(logo, '/mark.svg'), load(sprite, '/story-logos.67746f1c.webp')])
    // The letters decide where there is room for the picture. It does not wait for them forever.
    await Promise.race([document.fonts.ready, new Promise(done => setTimeout(done, 1500))])
    if (calm) steps[0].append(play)
    paint()
    let sizeFrame=0
    const sizeAgain=()=>{sizeFrame ||= requestAnimationFrame(()=>{sizeFrame=0;measure()})}
    const size = new ResizeObserver(sizeAgain)
    for (const el of [canvas, ...holes, ...all('.step > :not(details)')]) size.observe(el)
    size.observe(header)
    addEventListener('resize',sizeAgain,{passive:true})
    window.visualViewport?.addEventListener('resize',sizeAgain,{passive:true})
    watch.observe(canvas)
    addEventListener('scroll', () => { wind(); ask() }, {passive: true})
    portrait.addEventListener('change', measure)
    root.addEventListener('pointermove', point)
    // After a history-cache restore, detached bitmaps may no longer contain what was painted.
    // Start a new round; any painting that was suspended in the previous round stops.
    addEventListener('pageshow', event => { if (event.persisted) restorePicture() })
    document.addEventListener('visibilitychange', restorePicture)
    beads.addEventListener('contextrestored', restorePicture)
    dark.addEventListener('change', paint)
    still.addEventListener('change', () => { calm = still.matches; wind(); paint() })
    await files // The marks come onto the beads when they are here.
    paint()
  }
  begin()
}

if (one('.stage canvas') && 'IntersectionObserver' in window && 'ResizeObserver' in window) story(one('.stage canvas'))

// Give headings and marks one small entrance. Links stay put and nothing starts hidden.
function revealSections() {
  const still = matchMedia('(prefers-reduced-motion: reduce)')
  if (still.matches || !('IntersectionObserver' in window) || !Element.prototype.animate) return
  const tools = one('.works')
  if (!tools) return
  const easing = 'cubic-bezier(.18,.75,.28,1)'
  const entering = new IntersectionObserver(entries => {
    // The shorter, still layout can expose another heading before the media event arrives.
    if (still.matches) return
    let order = 0
    for (const { target, isIntersecting } of entries) if (isIntersecting) {
      entering.unobserve(target)
      if (target.tagName === 'H2') {
        target.animate([{ transform: 'translateY(16px)' }, { transform: 'none' }],
          { id: 'section-in', duration: 480, easing })
        continue
      }
      // Do not observe the individual marks until the collection comes into view.
      if (target === tools) {
        for (const mark of all('li img', tools)) entering.observe(mark)
        continue
      }
      target.animate([{ opacity: .5, transform: 'translateY(6px) scale(.9)' }, { opacity: 1, transform: 'none' }],
        { id: 'tool-in', duration: 360, delay: order++ % 4 * 40, easing, fill: 'backwards' })
    }
  })
  for (const heading of all('main h2')) if (!heading.closest('.stage-caption')) entering.observe(heading)
  entering.observe(tools)
  still.addEventListener('change', () => {
    entering.disconnect()
    for (const animation of document.getAnimations()) if (animation.id === 'tool-in' || animation.id === 'section-in') animation.cancel()
  }, { once: true })
}

revealSections()
