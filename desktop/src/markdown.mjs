// @ts-check
// Markdown to a small tree. Nothing here makes HTML, and text that is not
// understood stays as text. Odd input costs no more time than plain input.
// The phone page loads this same file, so its types are in comments.
/**
 * @typedef {string|{type:'break'}|{type:'code';text:string}|
 *   {type:'strong'|'em'|'del';children:Inline[]}|{type:'link';to:string;children:Inline[]}} Inline
 * @typedef {{done:boolean|null;blocks:Block[]}} Item
 * @typedef {{type:'heading';level:number;text:Inline[]}|
 *   {type:'paragraph';text:Inline[]}|
 *   {type:'code';info:string;text:string}|
 *   {type:'list';start:number|null;items:Item[]}|
 *   {type:'quote';blocks:Block[]}|
 *   {type:'table';align:('left'|'center'|'right')[];rows:Inline[][][]}|
 *   {type:'rule'}} Block
 */

const RULE=/^ {0,3}([-*_])[ \t]*(?:\1[ \t]*){2,}$/
const HEADING=/^ {0,3}(#{1,6})[ \t]+(.+)$/
const UNDERLINE=/^ {0,3}(?:={3,}|-{3,})[ \t]*$/
// The whole run or none of it. A shorter one would be tried again for each mark.
const FENCE=/^[ \t]*(`{3,}(?!`)|~{3,}(?!~))([^`]*)$/
const ITEM=/^[ \t]*([-*+]|\d{1,9}[.)])(?:[ \t]+(.*))?$/
const QUOTE=/^ {0,3}> ?/
const DEEPEST=8

/** Only a plain web address can be a link. @param {string} to @returns {string|null} */
export function webLink(to){
  try{
    const url=new URL(to)
    return /^https?:$/.test(url.protocol)&&!url.username&&!url.password?url.href:null
  }catch{return null}
}
/** @param {Inline[]} nodes @returns {string} */
export const plain=nodes=>nodes.map(n=>
  typeof n==='string'?n:n.type==='break'?' ':n.type==='code'?n.text:plain(n.children)).join('')
/** @param {string} text */
export const parse=text=>blocks(text.replace(/\r\n?/g,'\n').replace(/\0/g,'\uFFFD').split('\n'),0)

/** @param {string} line */
function indent(line){
  let n=0
  for(const c of line){if(c===' ')n++;else if(c==='\t')n+=4-n%4;else break}
  return n
}
/** @param {string} line @param {number} n */
const outdent=(line,n)=>n?' '.repeat(Math.max(0,indent(line)-n))+line.trimStart():line

/** An escaped bar belongs to its cell. NUL can stand in, as parse removes it. @param {string} line */
function cells(line){
  const row=line.trim().replace(/\\\|/g,'\0').replace(/^\|/,'')
  return (row.endsWith('|')?row.slice(0,-1):row).split('|').map(c=>c.replace(/\0/g,'|').trim())
}
/** @param {string[]} lines @param {number} i */
function columns(lines,i){
  const under=lines[i+1]??''
  if(!lines[i].includes('|')||!under.includes('-')||!/^[\s|:-]+$/.test(under))return null
  const marks=cells(under)
  return marks.length===cells(lines[i]).length&&marks.every(c=>/^:?-+:?$/.test(c))?marks:null
}
const STARTS=[RULE,HEADING,FENCE,QUOTE,/^[ \t]*(?:[-*+]|1[.)])[ \t]/]
/** @param {string[]} lines @param {number} i */
const interrupts=(lines,i)=>STARTS.some(r=>r.test(lines[i]))||!!columns(lines,i)

/** @param {string[]} lines @param {number} depth @returns {Block[]} */
function blocks(lines,depth){
  if(depth>DEEPEST)return [{type:'paragraph',text:[lines.join('\n')]}]
  /** @type {Block[]} */
  const out=[]
  let i=0
  /** @param {(line:string)=>boolean} more */
  function take(more){
    const from=i
    while(i<lines.length&&more(lines[i]))i++
    return lines.slice(from,i)
  }
  /** @returns {Block} */
  function list(){
    const base=indent(lines[i])+2, first=/^[ \t]*\d/.test(lines[i])?parseInt(lines[i]):null
    /** @type {Item[]} */
    const items=[]
    for(;;){
      const m=i<lines.length&&indent(lines[i])<base&&!RULE.test(lines[i])?ITEM.exec(lines[i]):null
      if(!m||/\d/.test(m[1])!==(first!==null))break
      const text=m[2]??'', task=/^\[([ xX])\][ \t]/.exec(text), inner=indent(lines[i])+m[1].length+1
      const body=[task?text.slice(4):text]
      i++
      while(i<lines.length){
        const from=i
        take(l=>!l.trim())
        if(i===lines.length)break
        // A deeper line is inside the item. Any other only finishes its sentence.
        if(indent(lines[i])<base&&(i>from||ITEM.test(lines[i])||interrupts(lines,i)))break
        for(let n=from;n<i;n++)body.push('')
        body.push(outdent(lines[i++],inner))
      }
      items.push({done:task?task[1]!==' ':null,blocks:blocks(body,depth+1)})
    }
    return {type:'list',start:first,items}
  }
  while(i<lines.length){
    const line=lines[i], fence=FENCE.exec(line), heading=HEADING.exec(line), align=columns(lines,i)
    if(!line.trim())i++
    else if(fence){
      const [,mark,info]=fence, inner=indent(line)
      i++
      const text=take(l=>{const end=l.trim();return end.length<mark.length||end!==mark[0].repeat(end.length)})
      i++
      out.push({type:'code',info:info.trim(),text:text.map(l=>outdent(l,inner)).join('\n')})
    }else if(heading){
      let text=heading[2].trim(), end=text.length
      while(text[end-1]==='#')end--
      if(/\s/.test(text[end-1]??''))text=text.slice(0,end).trim()
      out.push({type:'heading',level:heading[1].length,text:inline(text)})
      i++
    }else if(RULE.test(line)){out.push({type:'rule'});i++}
    else if(QUOTE.test(line))out.push({type:'quote',blocks:blocks(take(l=>QUOTE.test(l)).map(l=>l.replace(QUOTE,'')),depth+1)})
    else if(ITEM.test(line))out.push(list())
    else if(align){
      const head=cells(line)
      i+=2
      out.push({type:'table',align:align.map(c=>c.endsWith(':')?c.startsWith(':')?'center':'right':'left'),
        rows:[head,...take(l=>l.includes('|')).map(cells)].map(row=>row.map(c=>inline(c)))})
    }else if(indent(line)>=4)out.push({type:'code',info:'',text:take(l=>!l.trim()||indent(l)>=4).map(l=>outdent(l,4)).join('\n').trimEnd()})
    else if(UNDERLINE.test(lines[i+1]??'')){
      out.push({type:'heading',level:lines[i+1].includes('=')?1:2,text:inline(line.trim())})
      i+=2
    }else{
      const from=i++
      while(i<lines.length&&lines[i].trim()&&!interrupts(lines,i))i++
      // A short line was ended on purpose. A long one was only wrapped, but nobody
      // wraps at more than 120 letters, so there every end is on purpose.
      const own=lines.slice(from,i), wrapped=own.every(l=>l.length<=120)
      out.push({type:'paragraph',text:inline(own.map(l=>
        l.trim().replace(/\\$/,'')+(!wrapped||l.length<60||/( {2}|\\)$/.test(l)?'\n':' ')).join('').trim())})
    }
  }
  return out
}

const TOKEN=/\\[!-/:-@[-`{-~]|`+|\*+|_+|~~|!?\[|\n|<br ?\/?>|<https?:\/\/[^\s<>]+>|https?:\/\/[^\s<>*`"]+/gi
const LINK=/!?\[((?:[^[\]\\]|\\.|\[[^[\]]*\]){0,999})\]\((<[^<>\n]*>|(?:[^\s()<>]|\([^\s()]*\)){0,2048})(?: +"[^"]*")?\)/y

/** Finds the next run of exactly this many backticks. There must be one. @param {string} text @param {string} run @param {number} from */
function closing(text,run,from){
  for(;;){
    const i=text.indexOf(run,from)
    from=i+run.length
    while(text[from]==='`')from++
    if(from===i+run.length)return i
  }
}
/** @param {string} text @returns {Inline[]} */
export function inline(text,links=true){
  // Each mark can be open once, so this never gets deeper than five.
  /** @type {{mark:string;children:Inline[]}[]} */
  const open=[{mark:'',children:[]}]
  const token=new RegExp(TOKEN)
  // Where the last run of each length starts. No search begins without a match.
  const ticks=new Map([...text.matchAll(/`+/g)].map(m=>[m[0].length,m.index]))
  let at=0
  /** @param {Inline} node */
  function put(node){
    const list=open[open.length-1].children, last=list.length-1
    if(typeof node==='string'&&typeof list[last]==='string')list[last]+=node
    else if(node)list.push(node)
  }
  /** Marks that were never closed go back to being text. @param {number} size */
  function settle(size){
    for(const {mark,children} of open.splice(size)){put(mark);children.forEach(put)}
  }
  for(let m=token.exec(text);m;m=token.exec(text)){
    const s=m[0], c=s[0]
    put(text.slice(at,m.index))
    at=m.index+s.length
    if(c==='\\')put(s[1])
    else if(c==='\n'||/^<br/i.test(s))put({type:'break'})
    else if(c==='`'){
      // An escape can take the first tick of a run, so its length may be new.
      if((ticks.get(s.length)??0)<at)put(s)
      else{
        const end=closing(text,s,at)
        const code=text.slice(at,end).replace(/\n/g,' ')
        put({type:'code',text:code.startsWith(' ')&&code.endsWith(' ')&&code.trim()?code.slice(1,-1):code})
        at=end+s.length
      }
    }else if(c==='['||c==='!'){
      LINK.lastIndex=m.index
      const link=links&&LINK.exec(text)
      if(link){
        put({type:'link',to:link[2].replace(/^<|>$/g,''),children:inline(link[1]||(c==='!'?'Image':link[2]),false)})
        at=m.index+link[0].length
      }else put(s)
    }else if(/^<?http/i.test(s)){
      // The full stop, or the bracket around an address, is not part of it.
      let end=s.length, spare=s.split(')').length-s.split('(').length
      if(c!=='<')while(/[.,;:!?'\])}_]/.test(s[end-1])&&(s[end-1]!==')'||spare-->0))end--
      const to=s.slice(0,end).replace(/^<|>$/g,'')
      put(links?{type:'link',to,children:[to]}:s.slice(0,end))
      at=m.index+end
    }else{
      const before=text[m.index-1]??' ', after=text[at]??' '
      // A star after a letter, digit or slash is arithmetic or a file pattern.
      const opens=/\S/.test(after)&&!(c==='_'?/[\p{L}\p{N}_]/u:c==='*'?/[\w/]/:/^$/).test(before)
      const closes=/\S/.test(before)&&!(c==='_'&&/[\p{L}\p{N}_]/u.test(after))
      for(let left=s.length;left;){
        const fits=open.map(f=>f.mark[0]===c?f.mark.length:0)
        const size=[left===2?2:0,open[open.length-1].mark.length,2,1].find(n=>n&&n<=left&&fits.includes(n))
        const mark=c.repeat(Math.min(left,2))
        if(closes&&size){
          settle(fits.indexOf(size)+1)
          const [{children}]=open.splice(-1)
          put({type:c==='~'?'del':size===2?'strong':'em',children})
          left-=size
        }else if(opens&&left<4&&!open.some(f=>f.mark===mark)){open.push({mark,children:[]});left-=mark.length}
        else{put(c.repeat(left));left=0}
      }
    }
    token.lastIndex=at
  }
  put(text.slice(at))
  settle(1)
  return open[0].children
}
