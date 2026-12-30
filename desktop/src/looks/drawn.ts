import { ARRIVES, dye, type Look } from './look'

const TAU=Math.PI*2
const between=(low:number,at:number,high:number)=>Math.max(low,Math.min(high,at))
const ease=(at:number)=>{const x=between(0,at,1);return x*x*(3-2*x)}
const shadowed=(color:string)=>{
  const rgb=color.slice(1).match(/../g)!
  return 'rgb('+rgb.map(c=>Math.round(parseInt(c,16)*.45)).join(',')+')'
}

/** The spool of the logo, drawn: two reels and the thread that winds itself. */
export const draw:Look=(to,scene,now,w,h,still,dark)=>{
  const time=still?Math.max(0,...scene.threads.map(t=>t.at))+ARRIVES:now
  to.clearRect(0,0,w,h)
  const ink=dark?'#f2f4fa':'#171a3d',wood=dark?'#d9b98c':'#8a6a3d',bad=dark?'#ff8d86':'#b42318'
  const paint=(color:string)=>dark?color:shadowed(color)
  const edge=dark?'#141522':'#f2f4fa'
  const work=scene.threads.filter(t=>t.passed===null),over=scene.threads.filter(t=>t.passed!==null).reverse()
  const size=Math.min(w,h),cx=w*.54,cy=h*.5,rx=size*.2,ry=size*.07,half=size*.11,tall=size*.28
  const top=cy-tall/2,foot=cy+tall/2
  const spin=work.length?time*.16:0
  const on=work.length?work:over.slice(0,3)
  const stroke=(color:string,width:number)=>{
    to.lineJoin='round';to.lineCap='round'
    to.strokeStyle=edge;to.lineWidth=width+2;to.stroke()
    to.strokeStyle=color;to.lineWidth=width;to.stroke()
  }
  const flange=(y:number)=>{
    to.beginPath();to.ellipse(cx,y,rx,ry,0,0,TAU)
    to.fillStyle=paint(wood);to.fill()
    to.strokeStyle=edge;to.lineWidth=2;to.stroke()
    to.beginPath();to.ellipse(cx,y,rx*.22,ry*.22,0,0,TAU)
    to.fillStyle=dark?'#141522':'#f2f4fa';to.fill()
    for(let n=0;n<5;n++){
      const a=spin+n/5*TAU
      to.beginPath();to.ellipse(cx+Math.cos(a)*rx*.62,y+Math.sin(a)*ry*.62,rx*.08,ry*.08,0,0,TAU)
      to.fillStyle=dark?'#14152288':'#f2f4faaa';to.fill()
    }
  }
  flange(foot)
  to.beginPath()
  to.moveTo(cx-half,top);to.lineTo(cx-half,foot);to.ellipse(cx,foot,half,ry*.7,0,Math.PI,0,true)
  to.lineTo(cx+half,top);to.ellipse(cx,top,half,ry*.7,0,0,Math.PI,true)
  to.closePath();to.fillStyle=paint(wood);to.fill()
  const bands=Math.max(1,on.length)
  on.forEach((thread,i)=>{
    const y0=top+4+(foot-top-8)*i/bands,y1=top+4+(foot-top-8)*(i+1)/bands
    to.beginPath()
    to.moveTo(cx-half,y0);to.lineTo(cx-half,y1);to.ellipse(cx,y1,half,ry*.55,0,Math.PI,0,true)
    to.lineTo(cx+half,y0);to.ellipse(cx,y0,half,ry*.55,0,0,Math.PI,true)
    to.closePath();to.fillStyle=paint(dye(thread.mark));to.globalAlpha=.92;to.fill();to.globalAlpha=1
    const groove=spin*8
    to.beginPath()
    for(let y=y0;y<y1;y+=3){
      const wobble=Math.sin((y+groove)*0.7)*half*.08
      to.moveTo(cx-half+1,y);to.lineTo(cx+half-1+wobble,y)
    }
    to.strokeStyle=edge;to.globalAlpha=.25;to.lineWidth=1;to.stroke();to.globalAlpha=1
  })
  flange(top)

  const room=Math.max(1,Math.floor((h-16)/10))
  work.slice(0,room).forEach((thread,i,all)=>{
    const from=8+(i+.5)*(h-16)/all.length,toY=top+8+(i+.5)*(foot-top-16)/all.length
    to.beginPath();to.moveTo(4,from)
    to.bezierCurveTo(w*.22,from,cx-rx-8,toY,cx-half,toY)
    stroke(paint(dye(thread.mark)),2.2)
    if(work.length){
      const along=((time*.55+i*.37)%1+1)%1
      const x=4+(cx-half-4)*along
      const y=from+(toY-from)*ease(along)
      to.beginPath();to.arc(x,y,Math.max(2.2,size*.012),0,TAU)
      to.fillStyle=paint(dye(thread.mark));to.fill()
      to.strokeStyle=edge;to.lineWidth=1.5;to.stroke()
    }
  })

  over.slice(0,Math.floor((h-20)/16)).forEach((thread,i)=>{
    const y=14+i*16,arrive=ease((time-thread.at)/ARRIVES)
    to.beginPath();to.moveTo(cx+half,top+10)
    to.quadraticCurveTo(cx+rx+10,y,cx+half+(w-cx-half-18)*arrive,y)
    stroke(paint(thread.passed?dye(thread.mark):bad),2)
    if(arrive<1)return
    const x=w-16
    if(thread.passed){
      to.beginPath();to.arc(x,y,5,0,TAU)
      to.fillStyle=paint(dye(thread.mark));to.fill()
      to.strokeStyle=edge;to.lineWidth=1.5;to.stroke()
      to.beginPath();to.arc(x,y,2.2,0,TAU)
      to.strokeStyle=edge;to.lineWidth=1.2;to.stroke()
    }else{
      to.beginPath();to.moveTo(x-5,y-5);to.lineTo(x+4,y+4)
      to.moveTo(x-5,y+5);to.lineTo(x+4,y-4)
      to.moveTo(x-6,y);to.lineTo(x+6,y)
      stroke(bad,1.8)
    }
  })

  if(scene.waits){
    to.font='600 '+Math.max(12,Math.round(size*.08))+'px ui-monospace,Menlo,Consolas,monospace'
    to.textAlign='left';to.textBaseline='top'
    to.lineJoin='round';to.lineWidth=3;to.strokeStyle=edge
    to.strokeText('(!)',6,4)
    to.fillStyle=ink;to.fillText('(!)',6,4)
  }
}
