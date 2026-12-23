/* spool.ashlr.ai/?look says on the screen what this browser does with the page. It sends
   nothing. It runs before everything else and is written for old browsers, too, because it
   has to work where the page does not. */
(function () {
  'use strict'
  var wrong = [], frames = 0, pen = CanvasRenderingContext2D.prototype, clear = pen.clearRect, box, said = []
  function note(text) { if (wrong.indexOf(text) < 0) wrong.push(text) }
  addEventListener('error', function (e) { note(e.message ? e.message + ' in line ' + e.lineno : 'Not loaded: ' + (e.target.src || e.target.href)) }, true)
  addEventListener('unhandledrejection', function (e) { note(String(e.reason)) })
  addEventListener('securitypolicyviolation', function (e) { note('Blocked: ' + e.violatedDirective + ' ' + e.blockedURI) })
  pen.clearRect = function () { frames++; clear.apply(this, arguments) } // Each drawing starts with it.

  function say(name, text) {
    said.push(name + ': ' + text)
    box.firstChild.textContent = said.join('\n')
  }
  function wait(ms) { return new Promise(function (done) { setTimeout(done, ms) }) }
  /* How many times a second the browser draws, the longest time between two, and how often the story was drawn. */
  function count(ms) {
    return new Promise(function (done) {
      var start, last, n = 0, longest = 0, before = frames
      requestAnimationFrame(function tick(now) {
        if (start === undefined) start = now
        else { n++; longest = Math.max(longest, now - last) }
        last = now
        if (now - start < ms) requestAnimationFrame(tick)
        else done({rate: Math.round(n * 1000 / (now - start)), longest: Math.round(longest), drawn: frames - before})
      })
    })
  }

  async function look() {
    var story = document.querySelector('.story'), agent = navigator.userAgent, i, now, places = [], t
    box = document.createElement('div')
    box.style.cssText = 'position:fixed;z-index:99;left:0;right:0;bottom:0;max-height:70vh;overflow:auto;padding:14px 16px 90px;background:#171a3d;color:#fff'
    box.appendChild(document.createElement('pre')).style.cssText = 'padding:0;font-size:13px;line-height:1.5'
    document.body.appendChild(box)
    say('Browser', (agent.match(/(iPhone|iPad|Android|Mac) ?(OS )?[\d_.X ]*/) || [agent])[0].trim() + ', ' + (agent.match(/(Version|CriOS|Chrome|Firefox)\/[\d.]+/) || ['unknown'])[0])
    say('Less motion', matchMedia('(prefers-reduced-motion: reduce)').matches ? 'asked for in the settings' : 'not asked for')
    say('Window', innerWidth + ' by ' + innerHeight + ' of ' + screen.width + ' by ' + screen.height + ', ' + devicePixelRatio + ' dots a point')
    t = performance.now()
    for (i = 0, now = 0; i < 3e6; i++) now = (now * 31 + i) | 0
    say('A long sum', Math.round(performance.now() - t) + ' ms')
    say('Files', performance.getEntriesByType('resource').filter(function (e) { return /\.(js|css|woff2)|logos|mark/.test(e.name) }).map(function (e) {
      return e.name.split('/').pop() + ' after ' + Math.round(e.responseEnd) + ' ms' }).join(', '))
    say('Letters', document.fonts.check('20px Spool') ? 'here' : 'missing')
    now = await count(1500)
    say('Drawn', now.rate + ' times a second, longest wait ' + now.longest + ' ms') // About 30 is Low Power Mode.
    for (i = 0; i < 8; i++) {
      scrollTo({top: story.offsetHeight * i / 8, behavior: 'instant'})
      await wait(500)
      places.push((await count(400)).drawn)
    }
    scrollTo({top: 0, behavior: 'instant'})
    say('Story', (story.querySelectorAll('.live').length || 'one') + ' pictures, drawn ' + places.join(', ') + ' times at 8 places')
    say('Wrong', wrong.length ? wrong.join('; ') : 'nothing')
    say('Done', 'send a picture of this')
  }
  addEventListener('load', function () { setTimeout(look, 1500) })
})()
