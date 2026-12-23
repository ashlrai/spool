/* Draws the picture that people see beside a link to a page: its title in Spool's
   letters, and the endless loop. The build makes it, so it says what the page says.
   `brand/type.py` writes the letters. */
import { readFileSync } from 'node:fs'
import { crc32, deflateSync } from 'node:zlib'

const { letters, pairs } = JSON.parse(readFileSync(new URL('letters.json', import.meta.url), 'utf8'))
export const WIDTH = 1280, HEIGHT = 640
const COLORS = [[23, 26, 61], [162, 175, 255], [63, 75, 209]] // Ink, and the thread behind and in front, as in site.css.
const [INK, BEHIND, DYE] = COLORS.keys()
const STEPS = 85 // From paper to a color. Three times that, and paper, are the 256 colors that a small picture has.
const FINE = 8 // Each row of the picture is measured along this many lines.

/** The letters of a line with the place of each. Two o's in a row are the loop. */
function set(text) {
  let width = 0, last
  const known = text.toLowerCase().replace(/’/g, "'").match(/oo|./g).filter(sign => letters[sign])
  const signs = known.map(sign => {
    const at = width += pairs[`${last} ${sign}`] ?? 0
    width += letters[last = sign][0]
    return [sign, at]
  })
  return { signs, width }
}

/** An outline of the font as many short straight lines, at its place in the picture. */
const trace = (outline, x, y, size) => {
  const [start, ...parts] = outline, points = [start]
  for (const part of parts) {
    const [[a, b], [c, d, e, f, g, h]] = [points.at(-1), part]
    if (part.length === 2) points.push(part)
    else for (let i = 1; i <= 24; i++) {
      const t = i / 24, u = 1 - t, mix = (p, q, r, s) => u * u * u * p + 3 * u * u * t * q + 3 * u * t * t * r + t * t * t * s
      points.push([mix(a, c, e, g), mix(b, d, f, h)])
    }
  }
  return points.map(([u, v]) => [x + u * size / 1000, y - v * size / 1000])
}

/** Colors what the outlines hold. Those that overlap are one shape, and a hole turns the other way. */
function fill(picture, outlines, color) {
  const lines = []
  for (const points of outlines) points.forEach(([x, y], i) => {
    const [u, v] = points.at(i - 1), from = Math.min(y, v) * FINE - .5, to = Math.max(y, v) * FINE - .5
    for (let n = Math.max(0, Math.ceil(from)); n < Math.min(HEIGHT * FINE, to); n++) {
      (lines[n] ??= []).push([x + ((n + .5) / FINE - y) * (u - x) / (v - y), y > v ? 1 : -1])
    }
  })
  for (let y = 0; y < HEIGHT; y++) {
    const cover = new Float32Array(WIDTH), found = lines.slice(y * FINE, (y + 1) * FINE).filter(Boolean)
    if (!found.length) continue
    for (const cuts of found) {
      let turns = 0
      cuts.sort((a, b) => a[0] - b[0]).forEach(([from, way], i) => {
        if (!(turns += way)) return
        const to = Math.min(WIDTH, cuts[i + 1][0])
        for (let x = Math.floor(from); x < to; x++) cover[x] += (Math.min(to, x + 1) - Math.max(from, x)) / FINE
      })
    }
    cover.forEach((part, x) => {
      const step = Math.round(Math.min(1, part) * STEPS), at = y * (WIDTH + 1) + 1 + x
      if (!step) return
      // On top of another color there is no paper to mix with.
      const below = picture[at] && (picture[at] - 1) % STEPS + 1
      if (below <= step) picture[at] = color * STEPS + step
      else if (part > .5) picture[at] = color * STEPS + below
    })
  }
}

function png(picture) {
  const chunk = (name, data) => {
    const body = Buffer.concat([Buffer.from(name), data]), ends = Buffer.alloc(8)
    ends.writeUInt32BE(data.length)
    ends.writeUInt32BE(crc32(body), 4)
    return [ends.subarray(0, 4), body, ends.subarray(4)]
  }
  const head = Buffer.alloc(13)
  head.writeUInt32BE(WIDTH)
  head.writeUInt32BE(HEIGHT, 4)
  head.set([8, 3], 8) // Each byte names one of up to 256 colors.
  const mixed = COLORS.flatMap(color => Array.from({ length: STEPS }, (_, i) => color.map(part => Math.round(255 + (part - 255) * (i + 1) / STEPS))))
  return Buffer.concat([Buffer.from('\x89PNG\r\n\x1a\n', 'latin1'), ...chunk('IHDR', head),
    ...chunk('PLTE', Buffer.from([255, 255, 255, ...mixed.flat()])), ...chunk('IDAT', deflateSync(picture)), ...chunk('IEND', Buffer.alloc(0))])
}

/** Writes lines of [text, x, y, size] into the picture. */
function write(picture, ...lines) {
  const put = (color, letter) => fill(picture, lines.flatMap(([text, x, y, size]) => set(text).signs.flatMap(([sign, at]) =>
    letter(sign).flatMap(name => letters[name][1].map(outline => trace(outline, x + at * size / 1000, y, size))))), color)
  put(INK, sign => sign === 'oo' ? [] : [sign])
  put(BEHIND, sign => sign === 'oo' ? ['oo', 'behind'] : []) // Under the thread in front too, so no light shows where they meet.
  put(DYE, sign => sign === 'oo' ? ['oo'] : [])
}

// What all of them have: the name, and the loop that runs out of the picture.
const EMPTY = new Uint8Array((WIDTH + 1) * HEIGHT) // A zero goes before each row, and is paper everywhere else.
write(EMPTY, ['spool', 66, 566, 64], ['oo', 640, 818, 730])

/** @returns {Buffer} a PNG with these words, as large as they fit into three lines */
export function card(words) {
  let size = 172, lines
  do {
    size -= 4
    lines = ['']
    for (const word of words.split(' ')) {
      const longer = `${lines.at(-1)} ${word}`.trim()
      if (set(longer).width * size / 1000 <= WIDTH - 140) lines[lines.length - 1] = longer
      else lines.push(word)
    }
  } while (lines.length > 3 || lines.length * size > 340)
  const picture = EMPTY.slice()
  write(picture, ...lines.map((line, i) => [line, 66, 66 + size * (i + .74), size]))
  return png(picture)
}
