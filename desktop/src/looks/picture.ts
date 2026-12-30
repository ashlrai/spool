/** The factory as a picture made of characters. This is the same drawing as
 * `src/characters.rs`: only + − × ÷, square root and floor, so every computer
 * gets the same signs. */

export type Hue='ink'|'soft'|'dye'|'bad'|'wood'|'claude'|'anthropic'|'google'|'codex'|'openai'|'devin'
export type End='passed'|'failed'|'left'
export type Cell={sign:string;hue:Hue;light:number}
export type Account={name:string;hue:Hue;left:number|null;says:string}
export type PictureThread={account:number;name:string;start:number;end:[number,End]|null;rests:boolean;steps:number[]}
export type PictureScene={accounts:Account[];threads:PictureThread[];span:number;says:string;hint:string;dots:boolean}

const HUES:Hue[]=['ink','soft','dye','bad','wood','claude','anthropic','google','codex','openai','devin']
const EMPTY:Cell={sign:' ',hue:'ink',light:0}
const SIGNS=' 00000000.00002111,00001141:00222111;00221141\'11230000`21010000"11440000-00004400_00000044~00203500=00444400+00125600*00345600^11440000/01044120\\10501402|01131313(02414002)20141420<00244300>00423400!01231211#01677611%10844702&21626823@01576733'
const TILT=0.3,LEAVING=5,TAU=Math.PI*2

type Dot={ink:number;light:number;hue:Hue;wound:boolean}
const NONE:Dot={ink:0,light:0,hue:'ink',wound:false}
type Spool={x:number;top:number;bottom:number;half:number;pitch:number;spin:number}

const floor=Math.floor,sqrt=Math.sqrt
const clamp=(x:number,low:number,high:number)=>x<low?low:x>high?high:x
const trunc=(x:number)=>x<0?0:floor(x)

/** A sine that repeats after 1. */
function wave(x:number){
  x=x-floor(x)
  const y=x<0.5?16*x*(0.5-x):-16*(x-0.5)*(1-x)
  return y*(0.775+0.225*(y<0?-y:y))
}
/** Where on a turning spool something is that shows so far from its middle. */
function turn(x:number){
  const a=Math.min(x<0?-x:x,1)
  const rest=1.5707288+a*(-0.2121144+a*(0.074261-a*0.0187293))
  const turn=0.25-sqrt(1-a)*rest/TAU
  return x<0?-turn:turn
}
function ease(x:number){x=clamp(x,0,1);return x*x*(3-2*x)}
function cut(text:string,most:number){
  const chars=[...text]
  if(chars.length<=most)return text
  return chars.slice(0,Math.max(0,most-1)).join('')+'~'
}

class Canvas{
  w:number;h:number;dots:Dot[];text:Cell[]
  constructor(w:number,h:number){
    this.w=w;this.h=h
    this.dots=Array.from({length:w*h*8},()=>({...NONE}))
    this.text=Array.from({length:w*h},()=>({...EMPTY}))
  }
  dot(x:number,y:number,dot:Dot){
    const w=this.w*2,h=this.h*4
    if(x>=0&&y>=0&&x<w&&y<h)this.dots[trunc(y)*this.w*2+trunc(x)]=dot
  }
  say(x:number,y:number,text:string,hue:Hue,light:number){
    if(y>=this.h)return
    let i=0
    for(const sign of text){
      if(x+i<this.w)this.text[y*this.w+x+i]={sign,hue,light}
      i++
    }
  }
  line(from:number,to:number,thick:number,gap:number,hue:Hue,path:(at:number)=>number,look:(at:number)=>[number,number]){
    let x=floor(from)
    while(x<=to){
      const y=path(x+0.5),slope=path(x+1)-path(x)
      const steep=sqrt(1+slope*slope)
      const reach=(thick+gap+0.5)*steep
      const [ink0,light]=look(x)
      let at=floor(y-reach)
      while(at<=y+reach){
        const far=Math.abs((at+0.5-y)/steep)
        const ink=ink0*clamp(thick+0.5-far,0,1)
        if(ink>0.02)this.dot(x,at,{ink,light,hue,wound:false})
        else if(gap>0)this.dot(x,at,NONE)
        at+=1
      }
      x+=1
    }
  }
  reel(x:number,y:number,left:number|null,hue:Hue){
    const half=left!==null&&left>0?Math.round(1+4.5*left):0
    for(let i=0;i<12;i++){
      const far=Math.abs(i-5.5)
      for(let j=0;j<12;j++){
        const edge=j===1||j===10||(j===0||j===11)&&far<5
        let light:number,own:Hue
        if(edge){light=0.75;own='wood'}
        else if(j>1&&j<10&&j%2===1&&far<half){light=1-far*0.07;own=hue}
        else if(j>1&&j<10&&half===0&&far<1&&(left!==null||j%3>0)){light=0.5;own='wood'}
        else continue
        this.dot(x+i,y+j,{ink:1,light,hue:own,wound:false})
      }
    }
  }
  spool(s:Spool,wound:(y:number)=>[number,Hue]){
    const deep=s.half*TILT,thick=Math.max(s.half*0.11,1)
    const wood=(ink:number,light:number):Dot=>({ink,light,hue:'wood',wound:false})
    let y=floor(s.top-deep)
    while(y<=s.bottom+deep+thick+1){
      let x=floor(s.x-s.half)
      while(x<=s.x+s.half){
        const dx=x+0.5-s.x,dy=y+0.5,u=dx/s.half
        if(Math.abs(u)<1){
          const front=sqrt(1-u*u)*deep
          const side=0.25+0.7*clamp(0.75*front/deep-0.5*u,0,1)
          const v=(dy-s.top)/deep,low=(dy-s.bottom)/deep
          let dot:Dot|null=null
          if(u*u+v*v<=1)dot=this.face(s,u,v,wood)
          else if(dy<=s.top)dot=null
          else if(dy<=s.top+front+thick)dot=wood(side,side)
          else{
            const thread=Canvas.thread(s,dx,dy,deep,wound)
            if(thread)dot=thread
            else if(u*u+low*low<=1){
              const far=sqrt(u*u+low*low),from=wound(s.bottom)[0]
              const shade=clamp((far-from)/(1-from),0.25,1)
              const ink=(0.42-0.16*u-0.06*low)*shade
              dot=wood(ink,0.35+0.6*ink)
            }else if(dy>s.bottom&&dy<=s.bottom+front+thick)dot=wood(side,side)
          }
          if(dot)this.dot(x,y,dot)
        }
        x+=1
      }
      y+=1
    }
  }
  face(s:Spool,u:number,v:number,wood:(ink:number,light:number)=>Dot){
    const far=u*u+v*v
    const light=0.62-0.24*u-0.15*v
    let hole=false
    for(let n=0;n<6;n++){
      const at=s.spin+n/6
      const x=u-0.63*wave(at+0.25),y=v-0.63*wave(at)
      if(x*x+y*y<0.03)hole=true
    }
    const ink=far<0.0289||hole?0:far<0.0676?0.75:far>0.8464?0.95:0.5-0.24*u-0.15*v
    return wood(ink,light)
  }
  static thread(s:Spool,dx:number,dy:number,deep:number,wound:(y:number)=>[number,Hue]):Dot|null{
    let at=dy,round=0,found=wound(at)
    for(let i=0;i<3;i++){
      const u=dx/(s.half*found[0])
      round=1-u*u
      if(round<=0)return null
      at=dy-sqrt(round)*found[0]*deep
      found=wound(at)
    }
    if(at>s.bottom)return null
    const [thick,hue]=found
    const u=clamp(dx/(s.half*thick),-1,1)
    const place=turn(u)
    const shade=Math.max(ease((at-s.top)/(deep*1.1)),0.25)
    const lit=clamp(0.8*sqrt(round)-0.4*u+0.05,0.28,1)*shade
    if(hue==='wood'){
      const ink=(0.35+0.25*(1+wave(9*place+s.spin)))*(0.4+0.6*lit)
      return {ink,light:0.12+0.75*lit,hue,wound:false}
    }
    const turns=at/s.pitch+place-s.spin
    const groove=Math.abs(2*(turns-floor(turns))-1)
    const ridge=clamp(1.55-1.75*groove,0,1)
    const sheen=wave(3*(place-s.spin)+0.31*floor(turns))
    return {ink:ridge*(0.42+0.58*lit),light:(0.14+0.95*lit)*(0.9+0.18*sheen),hue,wound:true}
  }
  cells(dotted:boolean){
    const ORDER=[[0,8,2,10],[12,4,14,6],[3,11,1,9],[15,7,13,5]]
    const BITS=[1,8,2,16,4,32,64,128]
    const signs:[string,number[]][]=[]
    for(let i=0;i+9<=SIGNS.length;i+=9){
      const s=SIGNS.slice(i,i+9)
      signs.push([s[0],[...s.slice(1)].map(c=>Number(c)/9)])
    }
    for(let row=0;row<this.h;row++)for(let column=0;column<this.w;column++){
      const at=row*this.w+column
      if(this.text[at].sign!==' '||this.text[at].light!==0)continue
      const dots:Dot[]=Array.from({length:8},(_,i)=>this.dots[(row*4+floor(i/2))*this.w*2+column*2+i%2])
      const sum=dots.reduce((n,d)=>n+d.ink,0)
      if(sum<0.12)continue
      const inks=HUES.map(()=>0)
      for(const dot of dots)inks[HUES.indexOf(dot.hue)]+=dot.ink
      let hue:Hue='ink'
      for(const other of HUES)if(inks[HUES.indexOf(other)]>inks[HUES.indexOf(hue)])hue=other
      const wound=dots.some(d=>d.wound&&d.hue===hue)
      const light=dots.reduce((n,d)=>n+d.ink*d.light,0)/sum
      let sign=' '
      if(dotted&&!wound){
        let bits=0
        for(let i=0;i<8;i++){
          const order=ORDER[(row*4+floor(i/2))%4][(column*2+i%2)%4]
          const least=hue==='wood'?0.1+0.75*(order+0.5)/16:0.36
          if(dots[i].ink>least)bits|=BITS[i]
        }
        sign=bits===0?' ':String.fromCharCode(0x2800+bits)
      }else{
        const peak=dots.reduce((n,d)=>Math.max(n,d.ink),0)
        let best=Infinity,pick=' '
        for(const [mark,shape] of signs){
          let far=0
          for(let i=0;i<8;i++){
            const miss=shape[i]-0.92*dots[i].ink*dots[i].ink/peak
            far+=miss*miss
          }
          if(far<best){best=far;pick=mark}
        }
        sign=pick
      }
      this.text[at]={sign,hue,light:clamp(Math.round(light*8),1,8)}
    }
    return this.text
  }
}

function places(scene:PictureScene,active:PictureThread[],h:number){
  const rows=(n:number)=>Math.max(3,active.filter(t=>t.account===n).length)
  const order=scene.accounts.map((_,n)=>n)
  order.sort((a,b)=>Number(!active.some(t=>t.account===a))-Number(!active.some(t=>t.account===b)))
  let room=Math.max(0,h-3)
  const taken:[number,number][]=[]
  const busy=order.filter(n=>active.some(t=>t.account===n)).length
  const fair=Math.max(3,floor(room/Math.max(1,busy)))
  for(const n of order){
    if(room>=3){
      const own=Math.min(rows(n),fair,room)
      room-=own
      taken.push([n,own])
    }
  }
  taken.sort((a,b)=>a[0]-b[0])
  const gap=Math.min(3,floor(room/Math.max(1,taken.length)))
  let at=floor((h-2-(h-3-room)-gap*Math.max(0,taken.length-1))/2)
  return taken.map(([n,own])=>{
    const row=at
    at+=own+gap
    return [n,row,own] as [number,number,number]
  })
}

/** Whether anything moves at that moment. */
export function pictureMoves(scene:PictureScene,now:number){
  return scene.threads.some(t=>{
    const ends=t.end?.[0]
    return t.start<=now&&(ends===undefined?!t.rests||now-t.start<LEAVING:now-ends<LEAVING)
  })
}

/** The picture at a moment, row by row. */
export function picture(scene:PictureScene,now:number,w:number,h:number):Cell[]{
  const canvas=new Canvas(w,h)
  const hint=[...scene.hint].length
  const last=Math.max(0,h-1)
  canvas.say(Math.max(0,w-hint-2),last,scene.hint,'soft',5)
  canvas.say(2,last,cut(scene.says,Math.max(0,w-hint-5)),'ink',8)
  if(w<50||h<14)return canvas.text
  const wide=w*2,high=h*4
  const past=(t:PictureThread)=>t.end?([now-t.end[0],t.end[1]] as [number,End]):null
  const active=scene.threads.filter(t=>t.start<=now&&(past(t)===null||past(t)![0]<LEAVING))
  active.sort((a,b)=>b.start-a.start)
  const works=(t:PictureThread)=>!t.rests&&(past(t)===null||past(t)![0]<0)
  const moving=active.some(works)?now:Math.min(now,scene.threads.reduce((last,t)=>t.end?Math.max(last,t.end[0]):last,0))

  const half=floor(Math.min(high*0.345,wide*0.135))
  const x=floor(wide*0.585)
  const tall=Math.min(high-14-2*half*TILT-half*0.11,half*2.7)
  const top=floor((high-6-tall)/2)
  let passed=0
  for(const t of scene.threads){
    const end=past(t)
    if(end&&end[1]==='passed'&&end[0]<scene.span)passed+=ease((end[0]-2)/2)
  }
  const base=0.34+0.38*passed/(passed+2)
  const own:Hue=passed>0?'dye':'wood'
  const spool:Spool={x,top,bottom:top+tall,half,pitch:4.6,spin:moving*0.06}
  const turns=active.map(t=>{
    const took=now-t.start
    const gone=past(t)?ease((past(t)![0]-3)/2):0
    return ease((took-1)/2)*(1.6+3*took/(took+600))*(1-gone)
  })
  const gaps=turns.reduce((n,turn)=>n+1.5*Math.min(turn,1),0)
  const tight=Math.min(1,0.72*tall/Math.max(1,turns.reduce((n,t)=>n+t,0)*spool.pitch+gaps))
  let at=top+half*TILT*0.8+spool.pitch
  const bands=active.map((t,i)=>{
    const from=at
    at+=turns[i]*tight*spool.pitch
    const band:[number,number,Hue]=[from,at,scene.accounts[t.account].hue]
    at+=1.5*Math.min(turns[i],1)*tight
    return band
  })
  const wound=(y:number):[number,Hue]=>{
    const band=bands.find(([from,to])=>y>=from&&y<to)
    if(!band)return [base,own]
    return [base+0.06+0.06*Math.min(1,Math.min(y-band[0],band[1]-y)/1.5),band[2]]
  }

  const out=spool.bottom-1.5*spool.pitch
  const level=Math.min(floor(high*0.6/4)*4+2,high-26)
  const begin=x+half*base
  const main=(place:number)=>out+(level-out)*ease((place-begin)/((wide-begin)*0.45))
  const over=scene.threads.flatMap(t=>{
    const end=past(t)
    return end?[[end[0],end[1],t] as [number,End,PictureThread]]:[]
  }).filter(([ago,end])=>end!=='left'&&ago>=2&&ago<scene.span)
  over.sort((a,b)=>b[0]-a[0])
  if(over.length){
    const look=(place:number):[number,number]=>{
      const pulse=wave((place-moving*5)/18)
      return [0.8+0.2*pulse,0.9+0.1*pulse]
    }
    canvas.line(begin-1,wide,1,0,'dye',main,look)
  }
  canvas.spool(spool,wound)

  const names=Math.min(floor(w*17/100),scene.accounts.reduce((n,a)=>Math.max(n,[...a.name].length,[...a.says].length),0))
  const start=(names+3)*2
  const threads:[number,number,boolean][]=[]
  for(const [n,row,rows] of places(scene,active,h)){
    const account=scene.accounts[n]
    const mine=active.map((t,i)=>t.account===n?i:-1).filter(i=>i>=0)
    const busy=mine.some(i=>works(active[i]))
    const middle=row+floor((rows-1)/2)
    const say=(line:number,text:string,hue:Hue,light:number)=>{
      text=cut(text,names)
      canvas.say(names+1-[...text].length,line,text,hue,light)
    }
    say(middle-1,account.name,busy?'ink':'soft',8)
    say(middle,account.says,'soft',6)
    canvas.reel(start,middle*4-4,account.left,account.hue)
    for(let n=0;n<mine.length;n++){
      const many=mine.length,alone=mine.length<=rows
      const place=alone?Math.ceil((rows-many)/2)+n:floor(n*rows/many)
      threads.push([mine[n],row+place,alone])
    }
  }
  threads.sort((a,b)=>b[0]-a[0]||b[1]-a[1]||Number(b[2])-Number(a[2]))
  const from=start+13
  for(const [i,row,alone] of threads){
    const thread=active[i],y=row*4+2
    const hue=scene.accounts[thread.account].hue
    const to=x-half*(base+0.1)
    const meets=Math.max(bands[i][1],bands[i][0]+1)-0.5*spool.pitch
    const room=Math.max(0,floor((to-from)/2-15))
    const name=room<6||!alone?'':cut(thread.name,Math.min(room,26))
    const bend=from+([...name].length+5)*2
    const path=(place:number)=>y+(meets-y)*ease((place-bend)/(to-bend))
    const took=now-thread.start
    let left=from,right=from+(to+1-from)*ease(took/1.5)
    let ink=0.75,light=0.75,frayed=0
    const end=past(thread)
    if(end&&(end[1]==='passed'||end[1]==='left'))left+=(to+1-from)*ease(end[0]/2)
    else if(end&&end[1]==='failed'){
      frayed=ease(end[0]/2)
      right-=16*frayed
      ink-=0.3*ease((end[0]-2.5)/2.5)
      light-=0.6*ease((end[0]-2)/3)
    }
    const pulse=(place:number):[number,number]=>{
      if(thread.rests||thread.end)return [ink,light]
      const pulse=wave((place-moving*9)/22)
      const step=thread.steps.some(step=>{
        const on=from+(to-from)*(now-step)/3
        return Math.abs(place-on)<3
      })
      return step?[1,1]:[ink+0.12*pulse,light+0.18*pulse]
    }
    canvas.line(left,right,thread.rests?0.6:0.75,1.1,hue,path,pulse)
    if(frayed>0){
      for(const side of [-1,0,1]){
        const apart=(place:number)=>{
          const far=clamp((place-right+10)/22,0,1)
          return path(Math.min(place,right))+frayed*far*far*(side*9+5)
        }
        canvas.line(right-10,right+12-3*side,0.5,0,hue,apart,()=>[ink,light])
      }
    }
    if(name&&left<=from)canvas.say(floor(start/2)+9,row,' '+name+' ','ink',6)
  }

  const edge=x+half+4
  const column=(ago:number)=>trunc((edge+(wide-edge-4)*ago/scene.span)/2)
  const named=over.map(()=>false)
  const roomy=wide-edge>48
  for(const [kind,most] of [['passed',6],['failed',3]] as [End,number][]){
    let from=0,count=0
    for(let i=over.length-1;i>=0;i--){
      const [ago,end]=over[i]
      const at=column(ago)
      if(roomy&&end===kind&&count<most&&at>=from&&at+14<w){
        named[i]=true
        count++
        from=at+3
      }
    }
  }
  let above=h,below=0
  over.forEach(([ago,end,thread],i)=>{
    const columnAt=column(ago)
    const row=trunc(main(columnAt*2)/4)
    const hue=scene.accounts[thread.account].hue
    const minutes=floor(ago/60)
    const when=minutes===0?'now':minutes<60?minutes+' min':floor(minutes/60)+' h'
    const least=[...when].length+2
    const text=(most:number)=>cut(thread.name,Math.max(0,most-least))+', '+when
    if(end==='passed'){
      const line=Math.min(above-1,Math.max(0,row-2))
      if(named[i]&&line>0){
        above=line
        for(let y=line+1;y<row;y++)canvas.say(columnAt,y,'|',hue,3)
        canvas.say(columnAt,line,text(w-columnAt),'ink',7)
      }
      canvas.say(columnAt,row,'@',hue,8)
      return
    }
    const line=Math.max(below+1,row+2)
    if(named[i]&&line+2<h){
      below=line
      for(let y=row+1;y<line;y++)canvas.say(columnAt,y,'|','bad',6)
      canvas.say(Math.max(0,columnAt-1),line,'/|\\ '+text(w-columnAt-3),'bad',8)
    }else canvas.say(columnAt,row+1,"'",'bad',8)
  })
  return canvas.cells(scene.dots)
}

export const pictureText=(cells:Cell[],w:number)=>
  Array.from({length:Math.ceil(cells.length/Math.max(1,w))},(_,row)=>
    cells.slice(row*w,row*w+w).map(cell=>cell.sign).join('').replace(/\s+$/,'')).join('\n')+(cells.length?'\n':'')

const MARK:Record<string,Hue>={claude:'claude','claude-code':'claude','claude-duet':'claude',anthropic:'anthropic',
  gemini:'google',antigravity:'google',codex:'codex',openai:'openai',devin:'devin'}
const HUE:Record<Hue,string>={ink:'#f2f4fa',soft:'#aab2cc',dye:'#a2afff',bad:'#ff8d86',wood:'#d9b98c',
  claude:'#e8937a',anthropic:'#cfa183',google:'#6aa6ff',codex:'#9a91ff',openai:'#3cc79f',devin:'#4fd6bd'}

/** The companion's few facts, as the terminal picture needs them. */
export function factory(scene:{tip:string;threads:{name:string;agent:string;mark:string;at:number;passed:boolean|null}[]
  status?:{running:number}|null}):PictureScene{
  const accounts:Account[]=[]
  const index=(mark:string,agent:string)=>{
    const hue=MARK[mark]??'soft',name=agent||mark||'Job'
    let at=accounts.findIndex(account=>account.hue===hue&&account.name===name)
    if(at<0){at=accounts.length;accounts.push({name,hue,left:null,says:''})}
    return at
  }
  return {accounts,span:600,says:scene.status?scene.status.running+' running':scene.tip,hint:'',dots:true,
    threads:scene.threads.map(thread=>({account:index(thread.mark,thread.agent),name:thread.name,
      start:thread.passed===null?thread.at:thread.at-60,end:thread.passed===null?null:[thread.at,thread.passed?'passed':'failed'],
      rests:false,steps:[]}))}
}

const shadowed=(color:string)=>{
  const rgb=color.slice(1).match(/../g)!
  return 'rgb('+rgb.map(c=>Math.round(parseInt(c,16)*.45)).join(',')+')'
}

/** Paint a character picture on the companion canvas. */
export function paint(to:CanvasRenderingContext2D,cells:Cell[],wide:number,high:number,w:number,h:number,dark:boolean){
  const cellW=w/wide,cellH=h/high
  to.font='600 '+Math.max(8,Math.floor(cellH*.9))+'px ui-monospace,Menlo,Consolas,monospace'
  to.textAlign='center';to.textBaseline='middle'
  to.lineJoin='round';to.lineWidth=2;to.strokeStyle=dark?'#141522':'#f2f4fa'
  cells.forEach((cell,i)=>{
    if(cell.sign===' ')return
    const x=i%wide,y=Math.floor(i/wide)
    const left=(x+.5)*cellW,top=(y+.5)*cellH
    const color=HUE[cell.hue]
    to.globalAlpha=.72;to.strokeText(cell.sign,left,top)
    to.globalAlpha=cell.light/8;to.fillStyle=dark?color:shadowed(color);to.fillText(cell.sign,left,top)
  })
  to.globalAlpha=1
}
