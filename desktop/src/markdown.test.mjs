// Run from the checkout with Node 22+
// node --experimental-strip-types --test desktop/src/markdown.test.mjs
import assert from 'node:assert/strict'
import test from 'node:test'
import { runInThisContext } from 'node:vm'
import { inline, parse, plain, webLink } from './markdown.ts'

const em = (...children) => ({type: 'em', children})
const strong = (...children) => ({type: 'strong', children})
const code = text => ({type: 'code', text})
const link = (to, ...children) => ({type: 'link', to, children})
const br = {type: 'break'}
const p = (...text) => ({type: 'paragraph', text})
const reads = (source, ...nodes) => assert.deepEqual(inline(source), nodes, source)
// Only this can stop a reader that never ends, and say so.
const ends = work => {
  globalThis.work = work
  return runInThisContext('work()', {timeout: 5000})
}

test('emphasis pairs, nests and stays text when it does not close', () => {
  reads('**bold** and *lean* and ~~gone~~ and _so_', strong('bold'), ' and ', em('lean'), ' and ', {type: 'del', children: ['gone']}, ' and ', em('so'))
  reads('***both***', strong(em('both')))
  reads('**bold *it***', strong('bold ', em('it')))
  reads('*it **b***', em('it ', strong('b')))
  reads('**a * b**', strong('a * b'))
  reads('**Note:**text', strong('Note:'), 'text')
  reads('这是**重点**内容', '这是', strong('重点'), '内容')
  for (const text of ['**never', '5 * 3 * 2', '~one~', 'a_b_c __init', '****']) reads(text, text)
})

test('file patterns and arithmetic keep their stars', () => {
  for (const text of ['src/*.ts and tests/*.ts', 'src/**/*.ts', '2*3*4', '2**8**2']) reads(text, text)
  reads('**src/** holds', strong('src/'), ' holds')
})

test('code keeps every mark inside it', () => {
  reads('`*a*` and ``b`c``', code('*a*'), ' and ', code('b`c'))
  reads('`` ` ``', code('`'))
  reads('`open', '`open')
  reads('\\*plain\\* \\d', '*plain* \\d')
})

test('an escaped backtick before another one is only text', () => {
  ends(() => reads('\\``', '``'))
  ends(() => reads('\\``` and `b`', '``` and ', code('b')))
})

test('links hold their address and a sentence keeps its full stop', () => {
  reads('[docs](https://a.dev/x_(y) "Title")', link('https://a.dev/x_(y)', 'docs'))
  reads('[`a[0]`](src/a.ts#L1)', link('src/a.ts#L1', code('a[0]')))
  reads('(see https://a.dev/x).', '(see ', link('https://a.dev/x', 'https://a.dev/x'), ').')
  reads('**https://a.dev/b_(c)**', strong(link('https://a.dev/b_(c)', 'https://a.dev/b_(c)')))
  reads('<https://a.dev>', link('https://a.dev', 'https://a.dev'))
  reads('![plot](https://a.dev/p.png)', link('https://a.dev/p.png', 'plot'))
  reads('![](p.png)', link('p.png', 'Image'))
  reads('[a](https://a.dev)**b**', link('https://a.dev', 'a'), strong('b'))
  reads('[half](https://a.dev', '[half](', link('https://a.dev', 'https://a.dev'))
  reads('[x] and [y]', '[x] and [y]')
})

test('a link can hold brackets', () => {
  ends(() => reads('[[]]()', link('', '[]')))
  ends(() => reads('[![ci](a.png)](https://a.dev) [[1]](b)', link('https://a.dev', '![ci](a.png)'), ' ', link('b', '[1]')))
})

test('only a plain web address can leave the app', () => {
  assert.equal(webLink('https://a.dev'), 'https://a.dev/')
  assert.equal(webLink('HTTP://a.dev/x'), 'http://a.dev/x')
  for (const to of ['javascript:alert(1)', 'java\nscript:alert(1)', ' javascript:alert(1)', 'data:text/html,x', 'file:///etc/passwd',
    'vbscript:x', 'mailto:a@b.co', '//a.dev', 'src/a.ts', '#top', 'https://bank.com@evil.dev', 'https://:x@evil.dev', '']) assert.equal(webLink(to), null, to)
})

test('HTML is only text, except a line break in a table cell', () => {
  reads('<script>alert(1)</script><img src=x onerror=y>', '<script>alert(1)</script><img src=x onerror=y>')
  reads('a<br>b<br/>c', 'a', br, 'b', br, 'c')
})

test('headings, rules and paragraphs', () => {
  const heading = (level, ...text) => ({type: 'heading', level, text})
  assert.deepEqual(parse('# One ##\n### C#\nText\n---\n***\n#tag'), [heading(1, 'One'), heading(3, 'C#'), heading(2, 'Text'), {type: 'rule'}, p('#tag')])
  assert.deepEqual(parse('\r\n \r\na\r\n\r\nb'), [p('a'), p('b')])
  assert.deepEqual(parse(''), [])
})

test('a short line ends where it was ended and a wrapped line flows on', () => {
  const long = 'This sentence was wrapped by an editor that keeps lines under eighty'
  assert.deepEqual(parse('Tests: 12\nBuild: ok'), [p('Tests: 12', br, 'Build: ok')])
  assert.deepEqual(parse(long + '\ncolumns.'), [p(long + ' columns.')])
  assert.deepEqual(parse(long + '  \ncolumns.'), [p(long, br, 'columns.')])
  assert.deepEqual(parse(long + '\\\ncolumns.'), [p(long, br, 'columns.')])
})

test('code blocks keep their text, even without an end', () => {
  assert.deepEqual(parse('```ts title\n\tif (a) {\n\n# no\n```\nafter'), [{type: 'code', info: 'ts title', text: '\tif (a) {\n\n# no'}, p('after')])
  assert.deepEqual(parse('```mermaid\ngraph TD\n  A-->B\n```'), [{type: 'code', info: 'mermaid', text: 'graph TD\n  A-->B'}])
  assert.deepEqual(parse('````\n```\n````'), [{type: 'code', info: '', text: '```'}])
  assert.deepEqual(parse('~~~\nopen'), [{type: 'code', info: '', text: 'open'}])
  assert.deepEqual(parse('Log\n\n    a\n      b\n\n    c'), [p('Log'), {type: 'code', info: '', text: 'a\n  b\n\nc'}])
})

test('lists nest, count, hold blocks and carry tasks', () => {
  const list = (start, ...items) => ({type: 'list', start, items: items.map(blocks => ({done: null, blocks}))})
  assert.deepEqual(parse('Do:\n- a\n  - b\n- c\n  wraps'), [p('Do:'), list(null, [p('a'), list(null, [p('b')])], [p('c', br, 'wraps')])])
  assert.deepEqual(parse('3. a\n\n   more\n\n   ```\n   x\n     y\n   ```\n4) b\n\nend'),
    [list(3, [p('a'), p('more'), {type: 'code', info: '', text: 'x\n  y'}], [p('b')]), p('end')])
  assert.deepEqual(parse('1. a\n  - b\n2. c'), [list(1, [p('a'), list(null, [p('b')])], [p('c')])])
  assert.deepEqual(parse('- a\n1. b'), [list(null, [p('a')]), list(1, [p('b')])])
  assert.deepEqual(parse('- [x] a\n- [ ] b\n- [c](d)')[0].items.map(i => i.done), [true, false, null])
  assert.deepEqual(parse('It shipped in\n2026. Then'), [p('It shipped in', br, '2026. Then')])
})

test('tables align, keep escaped bars and never drop a cell', () => {
  assert.deepEqual(parse('Rows:\n| a | b | c |\n|---|:-:|--:|\n| `x` \\| y | 2 |\n| 1 | 2 | 3 | 4 |\nend'), [p('Rows:'),
    {type: 'table', align: ['left', 'center', 'right'], rows: [[['a'], ['b'], ['c']], [[code('x'), ' | y'], ['2']], [['1'], ['2'], ['3'], ['4']]]}, p('end')])
  assert.deepEqual(parse('a | b\n--- | ---')[0].type, 'table')
  assert.deepEqual(parse('a | b\n---')[0].type, 'heading')
})

test('quotes hold blocks', () => {
  assert.deepEqual(parse('> a\n>\n> - b\nc'), [{type: 'quote', blocks: [p('a'), {type: 'list', start: null, items: [{done: null, blocks: [p('b')]}]}]}, p('c')])
})

test('plain text for the outline', () => {
  assert.equal(plain(inline('Use `x` in **[docs](a)**<br>now')), 'Use x in docs now')
})

// Input that makes a careless parser read the same text again and again.
test('very long and hostile text stays fast', () => {
  const n = 400_000, hostile = ['[', '*', '`', '_', '>', '<', '\\', '|', '#', ' ', '*a', '_a', '- ', '[a](', '![a', '[[a]', '[a](b "', '<https://a', '`a ', '1. ',
    '- item\n', 'word\n', '**a *b _c __d ~~e ', '|a|b|\n|-|-|\n'].map(s => s.repeat(n / s.length))
  hostile.push('# a' + ' '.repeat(n) + 'b', '# ' + '#'.repeat(n) + 'x', '-' + ' '.repeat(n) + 'x', 'a|b\n' + '-'.repeat(n) + 'x', 'https://a.dev/' + ')'.repeat(n),
    ('- a' + '\n'.repeat(400)).repeat(1000), Array.from({length: 900}, (_, i) => '`'.repeat(i + 1)).join('x'), Array.from({length: 900}, (_, i) => ' '.repeat(i) + '- x').join('\n'),
    '|'.repeat(n / 2) + '\n' + '|-'.repeat(n / 4), '~'.repeat(n) + '`', ' '.repeat(n / 10) + '```' + '\n'.repeat(n / 10), '` ' + 'a'.repeat(n) + '`')
  for (const text of hostile) {
    const start = performance.now()
    parse(text)
    const took = performance.now() - start
    assert.ok(took < 2000, JSON.stringify(text.slice(0, 12)) + ' took ' + took.toFixed() + ' ms')
  }
})

// The same numbers each time, so what went wrong once goes wrong again.
test('odd text is read to its end and loses no letter', () => {
  let state = 5
  const below = n => {
    state = Math.imul(state ^ state >>> 15, 0x2c1b3c6d) + 0x9e3779b9 | 0
    return ((state ^ state >>> 13) >>> 0) % n
  }
  const pick = from => from[below(from.length)]
  // Only small letters are counted. What may go, such as a line break in a table, has none.
  const valid = ['# one ##\n\ntwo **three *four*** and _five_\nsix\n---\n', '- a\n  - [ ] b\n\n    c\n- [X] d\n\n1. e\n2) f\n', '> g\n> > h\ni\n\n***\n',
    '| j | k |\n|:-:|--:|\n| `l` \\| m | n<BR>o |\n', '```ts p\n\tq\n\n```\n~~~\nr\n', '    s\n\n      t\n', '[u [v]](https://w.dev/(x)) ![y](z.png)<https://a.dev>, https://b.dev/c).\n', '`` d`e `` ~~f~~ \\*g\\* \\``h`\n']
  const pieces = ['*', '**', '_', '~~', '`', '```', '~~~', '[', ']', '](', '(', ')', '<', '>', '!', '|', '|-|', '---', '===', '- ', '1. ', '# ', '> ', '\n', '\n\n', '\r', ' ', '    ', '\t', '\\',
    '<BR>', 'https://', '\0', '\u00a0', '\u2028', '\ud800', '😀', 'é', 'ab']
  const text = () => {
    let text = below(8) ? pick(valid) : ''
    for (let left = 1 + below(text ? 4 : 12); left; left--) {
      const at = below(text.length + 1), other = pick(valid), from = below(other.length)
      text = text.slice(0, at) + pick([pick(pieces), other.slice(from, from + below(20)), pick(pieces).repeat(below(9))]) + text.slice(at + below(3) * below(9))
    }
    return text
  }
  const letters = node => typeof node === 'string' ? node : Array.isArray(node) ? node.map(letters).join('') :
    ['info', 'text', 'children', 'to', 'items', 'blocks', 'rows'].map(key => node[key] ? letters(node[key]) : '').join('')
  let given
  try {
    ends(() => {
      for (let n = 0; n < 20_000; n++) {
        given = text()
        const found = letters(parse(given))
        let at = 0
        for (const c of given.match(/[a-z]/g) ?? []) assert.ok(at = found.indexOf(c, at) + 1, 'lost ' + c)
      }
    })
  } catch (error) {
    error.message += ' in ' + JSON.stringify(given)
    throw error
  }
})
