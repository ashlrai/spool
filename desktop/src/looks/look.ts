/** A job at work, or one that came out within the last ten minutes. */
export type Thread={id:string;name:string;agent:string
  /** Whose logo its account has. */
  mark:string
  /** When it began or, once it is over, when it ended, in seconds. */
  at:number
  /** Null while an agent is at work. */
  passed:boolean|null}
export type Scene={
  /** A trusted queue reading and the lowest share left in any limit, in hundredths of a percent.
   * Null means no current report. Earlier versions sent no summary. */
  status?:{asOf:number;running:number;limits:number;lowest:number|null;until:number}|null
  /** The state in a few words. */
  tip:string
  /** Something waits for the person. */
  waits:boolean
  /** Those at work first, then what came out. In both, the oldest is first. */
  threads:Thread[]}
/** A look is one function in a file of its own. It gets the same few facts as every
 * other one, and only what is true may move: `still` says that nothing may. The window
 * is transparent, and what is behind it can have any color. */
export type Look=(to:CanvasRenderingContext2D,scene:Scene,now:number,wide:number,high:number,still:boolean,dark:boolean)=>void
export const LOOKS=['characters','drawn'] as const
export type LookName=typeof LOOKS[number]
export const LOOK_KEY='spool.companion-look'
export function chosenLook():LookName{
  try{const name=localStorage.getItem(LOOK_KEY);return name==='drawn'?'drawn':'characters'}
  catch{return 'characters'}
}
export function keepLook(name:LookName){
  try{localStorage.setItem(LOOK_KEY,name)}catch{/* A remembered look is optional. */}
}

/** The colors of the makers, bright enough for a dark background. */
export const dyes:Record<string,string>={claude:'#e8937a','claude-code':'#e8937a','claude-duet':'#e8937a',anthropic:'#cfa183',gemini:'#6aa6ff',
  antigravity:'#6aa6ff',codex:'#9a91ff',openai:'#3cc79f',devin:'#4fd6bd'}
export const dye=(mark:string)=>dyes[mark]??'#c3cade'
/** How long an end takes to arrive, in seconds. */
export const ARRIVES=3
/** Whether anything in the scene moves now. A quiet factory has a quiet picture. */
export const moves=(scene:Scene,now:number)=>scene.threads.some(t=>t.passed===null||now-t.at<ARRIVES)
