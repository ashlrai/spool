'use strict'
const {PI, cos, sin, min, max, hypot, floor} = Math
const clamp = v => min(1, max(0, v))
const ease = v => v * v * (3 - 2 * v)
const mix = (a, b, p) => a + (b - a) * p
// Safari 15 roundRect fallback.
CanvasRenderingContext2D.prototype.roundRect ??= function (...box) { this.rect(...box.slice(0, 4)) }

/* Morph one thread per tool. */
function story(canvas) {
  const style = (el, values) => Object.assign(el.style, values)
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
  let scanH=0,scanBase=0,scan=0,reserve=0
  let fullStage=0,fullRail=0,fullScene=0,fullCard=0
  style(caption,{padding:'0 20px 12px',background:'var(--paper)'})
  style(title,{fontSize:'clamp(26px,7.1vw,36px)',lineHeight:'1.08',marginBottom:'8px'})
  style(copy,{fontSize:'clamp(16px,4.25vw,19px)',lineHeight:'1.4'})
  const wash=document.createElement('div'), leaving=document.createElement('div')
  const oldTitle=title.cloneNode(false), oldCopy=copy.cloneNode(false)
  wash.className='caption-wash';leaving.className='caption-flight';leaving.setAttribute('aria-hidden','true')
  style(wash,{position:'absolute',inset:'0',borderRadius:'inherit',background:'var(--wash)',pointerEvents:'none'})
  style(leaving,{position:'absolute',inset:'18px 14px',display:'none',alignContent:'center',pointerEvents:'none'})
  for(const line of [title,copy])line.style.position='relative'
  leaving.append(oldTitle,oldCopy);caption.prepend(wash);caption.append(leaving)
  let flightKey='', incoming=[], outgoing=[]
  const words=steps.map(step=>[one('h1,h2',step),one('p',step)])
  const mapDetails=one('details',steps[1]), nightDetails=one('details',steps[2])
  const detailsTitle=document.createElement('h3')
  detailsTitle.textContent='Story details';detailsTitle.hidden=true
  style(detailsTitle,{fontSize:'21px',margin:'0 0 8px'})
  mapDetails.before(detailsTitle)
  let compact=false, compactExtra=0
  function compactChapters(active) {
    if (compact===active) return
    const before=root.getBoundingClientRect().height
    // Preserve accessible text and controls.
    for (const row of words.slice(1)) for (const el of row)
      style(el,{position:active?'absolute':'',width:active?'1px':'',height:active?'1px':'',overflow:active?'hidden':'',clipPath:active?'inset(50%)':'',whiteSpace:active?'nowrap':'',margin:active?'0':''})
    detailsTitle.hidden=!active
    for (const [i,step] of steps.slice(1).entries()) step.style.marginTop=active?`${[24,8,0][i]}px`:''
    for (const details of [mapDetails,nightDetails]) {
      const summary=one('summary',details)
      style(summary,{margin:active?'0':'',padding:active?'12px 14px':'',border:active?'1px solid var(--line)':'',borderRadius:active?'12px':'',background:active?'var(--wash)':'',color:active?'var(--ink)':''})
    }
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
    // Visual only; dissolve before overlap.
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
    // Trim rail and stage equally to preserve scrub.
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

  /* Incremental atlas; retain last picture. */
  let round = 0, painted = 0, marksReady = false
  async function paint() {
    const style = getComputedStyle(document.documentElement), turn = ++round
    color = Object.fromEntries(['paper', 'ink', 'soft', 'line', 'dye', 'behind', 'bead'].map(n => [n, style.getPropertyValue('--' + n).trim()]))
    beads.width = ROW * CELL
    beads.height = Math.ceil(marks.length / ROW) * CELL
    const c = beads.getContext('2d'), cell = document.createElement('canvas'), m = cell.getContext('2d')
    // Dedicated raster, not shared SVG.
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
    scanH=scanBase=scan=0
    const before=!continuous&&!wide&&portrait.matches&&!still.matches?one('#change').getBoundingClientRect().top+scrollY:null
    continuous = !wide && portrait.matches && !still.matches
    root.classList.toggle('continuous', continuous)
    if (!continuous) {reserve=0;compactChapters(false)}
    caption.hidden=!continuous
    // Pin after hero; keep evidence in flow.
    style(header,{position:continuous?'fixed':'',background:continuous?'var(--paper)':'',paddingTop:continuous?'max(12px,env(safe-area-inset-top))':'',paddingBottom:continuous?'12px':''})
    const top=header.getBoundingClientRect().height, view=CSS.supports('height','100dvh')?'100dvh':'100svh'
    document.documentElement.style.scrollPaddingTop=continuous?`${top}px`:''
    document.documentElement.style.overflowAnchor=continuous?'none':''
    for (const [i,hole] of holes.entries()) hole.style.display=continuous&&i?'none':''
    one('.pin').style.setProperty('--tail',continuous?'0px':'')
    style(track,{display:continuous?'block':'',position:continuous?'relative':'',inset:continuous?'auto':'',height:continuous?'calc(246svh + 42px)':'',pointerEvents:continuous?'none':'',overflowAnchor:continuous?'none':''})
    compactChapters(continuous)
    if (continuous) track.style.height=`calc(246svh + ${42+compactExtra}px)`
    style(stage,{top:continuous?`${top}px`:'',height:continuous?`calc(${view} - ${top}px)`:'',display:continuous?'flex':'',flexDirection:continuous?'column':'',justifyContent:continuous?'center':'',background:continuous?'var(--paper)':'',overflow:continuous?'visible':''})
    style(scene,{display:continuous?'block':'contents',position:continuous?'relative':'',overflow:continuous?'hidden':'',width:continuous?'100%':'',height:'',zIndex:continuous?'1':''})
    style(canvas,{position:continuous?'absolute':'',top:continuous?'0':'',height:continuous?`min(54svh,calc(${view} - ${top+150}px))`:'',flexShrink:continuous?'0':''})
    style(caption,{textAlign:continuous?'center':'',position:continuous?'relative':'',zIndex:continuous?'0':'',background:continuous?'transparent':'var(--paper)',margin:continuous?'0 12px 8px':'',padding:continuous?'18px 14px':'0 20px 12px',borderRadius:continuous?'22px':'',minHeight:'',display:continuous?'grid':'',alignContent:continuous?'center':'',overflow:continuous?'visible':''})
    flightKey='';leaving.style.display='none';wash.style.opacity=1
    if (continuous) {
      // Reserve tallest caption.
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
      scanH=W>=300&&films[0].shapes[2].time.h>=160?films[0].shapes[2].time.h:0
      scanBase=fullRail-fullStage
      fullRail+=nightScroll(0,1,scanH).extra+reserve
      track.style.height=fullRail+"px"
      if(before!==null){
        const delta=before-(one('#change').getBoundingClientRect().top+scrollY)
        reserve+=delta;fullRail+=delta;track.style.height=fullRail+"px"
      }
      scanBase+=reserve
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
    show(film, progress, 0)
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
    // Prefer nearby beads.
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
    // Bend without folding.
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

  /* Map: workers and resources around Spool; transpose on phones. */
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

function authorLanding(encoded){
 const raw=atob(encoded),events=[];let p=0,t=0
 const v=()=>{let n=0,s=1;for(let i=0;i<4;i++){if(p===raw.length)throw Error('Invalid receipt');const b=raw.charCodeAt(p++);n+=(b&127)*s;if(b<128)return n;s*=128}throw Error('Invalid receipt')}
 while(p<raw.length){
  const h=v(),n=h&15,multi=h>>4&1,groups=[];t+=h>>5
  if(t>=43200)throw Error('Invalid receipt')
  for(let i=0;i<n;i++){
   const g=v(),lane=g&15,count=(g>>4)+1,first=t-v()
   if(lane>8||first<-86400||groups.some(g=>g[0]===lane&&(g[2]<0)===(first<0)))throw Error('Invalid receipt')
   groups.push([lane,count,first])
  }
  const distinct=groups.reduce((a,g)=>a+g[1],0)-multi
  if(distinct<0||multi>distinct)throw Error('Invalid receipt')
  events.push([t,distinct,multi,groups])
 }
 if(events.length!==301||events.reduce((a,e)=>a+e[1],0)!==1423||events.flatMap(e=>e[3]).reduce((a,g)=>a+(g[2]<0?g[1]:0),0)!==114)throw Error('Invalid receipt')
 return events
}

// Immutable author/landing timestamps: p is fixed; q separates glyphs.
function authorLayout(events,width,height,down){
 const time=down?height*6:width-150,cross=down?width:height,begin=down?38:48,end=cross-(down?20:58),stride=(end-begin-17)/9
 const centers=Array.from({length:9},(_,i)=>begin+(i+.5)*stride),p=t=>t/43200*time
 const pack=(pts,center,band,max)=>{
  const placed=[],offsets=[0]
  for(let j=2.5;j<=band/2-1;j+=2.5)offsets.push(-j,j)
  for(const a of pts.sort((a,b)=>a.p-b.p||a.i-b.i)){
   const desired=Math.min(max,1.5+Math.log2(a.n+1)*.35);let found
   for(const r of [desired,Math.min(desired,2),Math.min(desired,1.45),.9,.65]){
    const outer=r+(a.extra||0)
    for(const d of offsets)if(Math.abs(d)+outer<=band/2&&placed.every(b=>Math.hypot(center+d-b.q,a.p-b.p)>=outer+b.outer+.15)){found={...a,q:center+d,r,outer};break}
    if(found)break
   }
   if(!found)throw Error('too dense at this view')
   placed.push(found)
  }
  return placed
 }
 const outcomes=pack(events.map(([at,distinct,multi],i)=>({i,p:p(at),n:Math.max(1,distinct),distinct,multi,extra:multi?.8:0})),end,down?29:46,down?3.1:3.5)
 const lookup=new Map(outcomes.map(o=>[o.i,o]))
 const sources=centers.flatMap((center,lane)=>pack(events.flatMap(([at,distinct,multi,groups],i)=>groups.filter(g=>g[0]===lane).map(([_,n,first])=>({i,p:p(first),n,lane,pre:first<0,to:lookup.get(i)}))),center,stride-3,down?2.7:3.5))
 return {time,centers,end,outcomes,sources,marks:[...sources,...outcomes]}
}

const landingReceipt=authorLanding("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")
function nightScroll(distance, span, h) {
  const extra = 5 * h / .552
  const u = extra ? clamp((distance - span * 2 / 3) / extra) : 0
  const s = u && u < 1 ? 2 : 3 * clamp((distance - extra * u) / span)
  return {s, u, extra}
}

function nightCamera(t, h, u) {
  const z = 6 ** (ease(clamp((u - .04) / .15)) - ease(clamp((u - .84) / .15)))
  const v = clamp((u - .21) / .6)
  const pan = (v < .08 ? v * v / .16 : v > .92 ? .92 - (1 - v) ** 2 / .16 : v - .04) / .92
  const y = (t - t / z) * pan, scale = h * z / t
  return {y, scale, at: p => (p - y) * scale}
}
  const laneMarks = ['claude-code','antigravity','devin','grok','cursor','instinct','anthropic','zai','']
  const laneNames = ['Claude Code','Antigravity','Devin','Grok Build','Cursor','Instinct','Anthropic','GLM','Unnamed']
  const laneTotals=Array(9).fill(0)
  for(const e of landingReceipt)for(const [i,n] of e[3])laneTotals[i]+=n
  const laneShort = ['CC','AG','DV','GB','CU','IN','AN','GLM','?']
  function night(box) {
    const down = !wide && (continuous || box.h > box.w)
    const h = down ? max(1, box.h - 107) : box.h
    const ww = down ? max(W,320) : max(box.w,840), hh = max(h,down?230:610)
    const layout=authorLayout(landingReceipt,ww,hh,down)
    const sx=down?W/ww:box.w/ww,sy=down?1:box.h/hh
    const cross=q=>down?q*sx:box.y+q*sy
    const top=down?box.y+89:box.y, bottom=top+h
    const x0=box.x+135*sx,x1=box.x+box.w-15*sx
    const lanes=layout.centers.map(cross), end=cross(layout.end)
    const rails=[...lanes,end], label = i => laneMarks.indexOf(tools[i].mark)
    return {kind:'night',time:{box,layout,down,h,top,bottom,x0,x1,cross,lanes,end,sx,sy},
      at:tools.map((_,i)=>{
        const l=label(i), first=l>=0&&tools.findIndex(t=>t.mark===laneMarks[l])===i
        return first?(down?[lanes[l],box.y+34,min(23,W/14),0,1]:[box.x+18*sx,lanes[l],29*sx,0,1]):
        down?[rails[i%rails.length],top,6,0,0]:[mix(x0,x1,(i+.5)/tools.length),rails[i%rails.length],6,0,0]
      }),
      line:tools.map((_,i)=>thread(t=>down?[rails[i%rails.length],mix(top,bottom,t)]:[mix(x0,x1,t),rails[i%rails.length]])),
      width:1,alpha:.09,own:0}
  }

  /* Start behind crossing. */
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
    // One side of the color split per tool.
    const behind = upto(3), few = Math.round(behind * n)
    const cut = j => j <= few ? behind * j / few : behind + (1 - behind) * (j - few) / (n - few)
    // Alternate crossing beads.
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
    const frame=nightScroll(head-top,max(1,scanBase||height-stage.clientHeight),scanH)
    scan=frame.u
    return frame.s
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
      show(hero,1,now/1000)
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
      if (!continuous || film.at!==s || film.scan!==scan || seen.has(canvas)) {
        alive = show(film, s, calm ? 0 : now / 1000) && !calm && seen.has(canvas) || alive
        film.at=s;film.scan=scan
      }
      if (!root.classList.contains('ready')) root.classList.add('ready')
    } else if (!calm) {
      for (const film of films) {
        if (fresh.includes(film) || !seen.has(film.el)) continue
        const progress = progressAt(film)
        if (progress !== film.at || (film === films[1] ? mapVisible : progress === 1))
          alive = show(film, progress, now / 1000) || alive
        film.at = progress
      }
    }
    if (alive) ask()
  }


  function show(film, s, t) {

    ;({W, H, tools} = film)
    const n = tools.length, k = min(film.shapes.length - 2, floor(s))
    let [a, b] = film.shapes.slice(k, k + 2), p = s - k - .2
    const apart = a.kind === 'loop', winding = apart || b.kind === 'loop'
    p = clamp(p / (winding ? continuous && film.el===canvas && b.kind==='loop' ? .55 : .7 : .6))
    if (apart) [a, b, p] = [b, a, 1 - p] // It unwinds as it was wound.
    ctx = film.el.getContext('2d')
    const {hub, time, ring} = {...a, ...b}, loose = a.kind === 'tangle'
    const shown = kind => kind === a.kind ? 1 - p : kind === b.kind ? p : 0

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
      // Preserve crossing gap.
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
      if (label(shown('night'))) hours(time, label(shown('night')) ** 3)
    }
    spots.forEach(place)
    name(spots[hot])
    return shown('night') < .98
  }

  // Wait for settled labels.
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


  /* Illustrative work in the map. */
  function jobs(t, pieces) {
    const left = tools.findIndex(o => o.group === 3)
    for (let j = 0; j < 9; j++) {
      const at = t / 3.4 + j / 9, trip = floor(at), u = (at - trip) * 2, out = u > 1, pick = trip * 7 + j * 13
      const i = out ? left + pick % (tools.length - left) : pick % left, {line} = pieces[i]
      const f = ease(out ? 2 - u : u) * (POINTS - 1), m = 2 * min(POINTS - 2, floor(f)), q = f - m / 2
      dot(mix(line[m], line[m + 2], q), mix(line[m + 1], line[m + 3], q), wide ? 5 : 3.5, out ? color.dye : tools[i].thread || color.ink)
    }
  }

  function hours({layout,down,h,top,bottom,x0,x1,cross,lanes,end,box,sx,sy},alpha) {
    const lens=nightCamera(layout.time,h,down&&continuous?scan:0)
    const position=(p,q)=>down?[cross(q),top+lens.at(p)]:[mix(x0,x1,p/layout.time),cross(q)]
    const scale=down?min(sx,lens.scale):min(sx,sy), start=down?lens.y:0, stop=start+(down?h/lens.scale:layout.time)
    const line=(a,b,c,d,tone=color.line,width=1)=>{
      ctx.beginPath();ctx.moveTo(a,b);ctx.lineTo(c,d);stroke(width,tone)
    }
    ctx.globalAlpha=alpha
    ctx.fillStyle=color.soft;type(11)
    const clock=t=>{const m=(1140+floor(t/60))%1440;return (floor(m/60)%12||12)+':'+String(m%60).padStart(2,'0')+' '+(m<720?'AM':'PM')}
    for(let t=0;t<=43200;t+=down&&lens.scale>.5?1800:7200){
      const p=layout.time*t/43200
      if(p<start||p>stop)continue
      if(down){const y=top+lens.at(p);line(36,y,W-4,y);const [a,b]=clock(t).split(' ');labelText(a,4,y-2);labelText(b,4,y+10)}
      else{const x=mix(x0,x1,p/layout.time);line(x,box.y+15,x,end+10);ctx.textAlign=t===43200?'right':'center';labelText(clock(t),x,end+min(27,34*sy));ctx.textAlign='left'}
    }
    for(const q of lanes) down?line(q,top,q,bottom):line(x0,q,x1,q)
    down?line(end,top,end,bottom,color.behind,1.5):line(x0,end,x1,end,color.behind,1.5)
    ctx.save();ctx.beginPath();down?ctx.rect(0,top,W,h):ctx.rect(x0,box.y,x1-x0,box.h);ctx.clip()
    for(const a of layout.sources){
      if(a.to.p<start||a.p>stop)continue
      const [x,y]=position(a.p,a.q),[u,v]=position(a.to.p,a.to.q),m=max(0,(down?v-y:u-x)*.45)
      ctx.globalAlpha=alpha*.55
      ctx.beginPath();ctx.moveTo(x,y)
      down?ctx.bezierCurveTo(x,y+m,u,v-m,u,v):ctx.bezierCurveTo(x+m,y,u-m,v,u,v)
      if(a.pre)ctx.setLineDash([3,3])
      stroke(.65+min(1.4,Math.log2(a.n+1)*.22),color.behind)
      if(a.pre)ctx.setLineDash([])
    }
    ctx.globalAlpha=alpha
    let count=0
    for(const a of layout.marks){
      if(a.p<start||a.p>stop)continue
      if(!a.to&&a.p<stop)count+=a.distinct
      const [x,y]=position(a.p,a.q),r=max(.6,a.r*scale)
      dot(x,y,r,a.to?(a.lane===8?color.paper:color.dye):a.distinct?color.ink:color.paper)
      if(a.lane===8||a.multi||a.distinct===0){ctx.beginPath();ctx.arc(x,y,r+(a.multi?.7*scale:0),0,2*PI);stroke(.7,color.behind)}
    }
    ctx.restore()
    ctx.fillStyle=color.ink;type(down?min(11,W/30):wide?13:9,600)
    for(let i=0;i<lanes.length;i++){
      const cell=marks.findIndex(el=>el.dataset.mark===laneMarks[i]),inTools=tools.some(t=>t.mark===laneMarks[i])
      if(down){
        if(!inTools&&cell>=0)bead(cell,lanes[i],box.y+34,min(23,W/14),0,alpha)
        ctx.textAlign='center';labelText(laneShort[i],lanes[i],box.y+61)
      }else{
        if(!inTools&&cell>=0)bead(cell,box.x+18*sx,lanes[i],29*sx,0,alpha)
        ctx.textAlign='left';labelText(wide?laneNames[i]:laneShort[i],box.x+38*sx,lanes[i]-2);type(9);labelText(String(laneTotals[i]),box.x+38*sx,lanes[i]+9);type(wide?13:9,600)
      }
    }
    if(down){
      ctx.fillStyle=color.ink;ctx.textAlign='left';type(12,600)
      labelText('Spool graph',box.x,box.y+12)
      ctx.textAlign='right';labelText(count.toLocaleString('en-US')+' commits',W-6,box.y+12)
      ctx.textAlign='center';type(10,600);labelText('Step',end,box.y+61)
      ctx.textAlign='left';type(10);ctx.fillStyle=color.soft
      if(start===0)labelText('114 author times before window',40,box.y+74)
    }else{ctx.textAlign='left';labelText('Landed',box.x+38*sx,end+4);type(11);ctx.fillStyle=color.soft;labelText('← 114 earlier author timestamps',x0,box.y+5)}
    ctx.textAlign='left';ctx.globalAlpha=1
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
  // Reduced-motion opt-in.
  const play = document.createElement('button')
  play.className = 'button play'
  style(play,{alignSelf:'start',border:'1.5px solid var(--line)',background:'var(--paper)',color:'var(--dye)'})
  play.textContent = 'Show it moving'
  play.onclick = () => {
    calm = false
    play.remove()
    wind()
    measure()
  }

  /* Wind lower thread. */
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
    // Alternate sides.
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
  // Position can change without resize.
  let layFrame=0
  const positions = new ResizeObserver(()=>{layFrame ||= requestAnimationFrame(()=>{layFrame=0;lay()})})
  positions.observe(turns)
  positions.observe(one('main'))

  // Coalesce restored atlas per frame.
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
    // Restore detached bitmaps.
    addEventListener('pageshow', event => { if (event.persisted) restorePicture() })
    document.addEventListener('visibilitychange', restorePicture)
    beads.addEventListener('contextrestored', restorePicture)
    dark.addEventListener('change', paint)
    still.addEventListener('change', () => { calm = still.matches; wind(); paint() })
    await files
    paint()
  }
  begin()
}

if (one('.stage canvas') && 'IntersectionObserver' in window && 'ResizeObserver' in window) story(one('.stage canvas'))

// Reveal without hiding content or moving links.
function revealSections() {
  const still = matchMedia('(prefers-reduced-motion: reduce)')
  if (still.matches || !('IntersectionObserver' in window) || !Element.prototype.animate) return
  const tools = one('.works')
  if (!tools) return
  const easing = 'cubic-bezier(.18,.75,.28,1)'
  const entering = new IntersectionObserver(entries => {
    // Still layout may expose headings.
    if (still.matches) return
    let order = 0
    for (const { target, isIntersecting } of entries) if (isIntersecting) {
      entering.unobserve(target)
      if (target.tagName === 'H2') {
        target.animate([{ transform: 'translateY(16px)' }, { transform: 'none' }],
          { id: 'section-in', duration: 480, easing })
        continue
      }

      if (target === tools) {
        for (const mark of all('li img,li i', tools)) entering.observe(mark)
        continue
      }
      target.animate([{ opacity: .5, transform: 'translateY(10px) scale(.92)' }, { opacity: 1, transform: 'none' }],
        { id: 'tool-in', duration: 460, delay: order++ % 6 * 55, easing, fill: 'backwards' })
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
