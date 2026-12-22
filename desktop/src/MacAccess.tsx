import { ShieldCheck } from 'lucide-react'
import { useReport, type Report } from './useReport'
import type { App } from './useSpool'

type Permission='accessibility'|'automation'
type Status=Report&{accessibility:boolean;chrome:'allowed'|'prompt'|'denied'|'closed'|'ambiguous'|'unavailable'}
const chrome:Record<Status['chrome'],string>={
  allowed:'Chrome automation allowed',
  prompt:'Chrome needs your approval',
  denied:'Chrome automation denied',
  closed:'Chrome is closed',
  ambiguous:'Multiple Chrome apps are running',
  unavailable:'Chrome status unavailable',
}
const guide:Record<Status['chrome'],string>={
  allowed:'Both checks passed. Keep each usage page open in a dedicated Chrome window while monitoring.',
  prompt:'Allow Spool to find and refresh your selected usage pages in Google Chrome.',
  denied:'In System Settings → Privacy & Security → Automation, enable Google Chrome for Spool, then check again.',
  closed:'Open Google Chrome and check again.',
  ambiguous:'Keep one instance of Google Chrome running, then check again.',
  unavailable:'Check Google Chrome and try again.',
}

export function MacAccess({app}:{app:App}){
  const {data,busy,error,load}=useReport<Status>(app,null)
  const disabled=busy||app.pendingOp
  const check=(request?:Permission)=>void load({op:'usageAccess',poolSha256:app.snapshot!.pool_sha256,...(request?{request}:{})})
  const access=!busy&&!error&&data
  return <section className="benefit" aria-label="Mac reader permissions">
    <div className="benefitTop">
      <ShieldCheck size={17} aria-hidden/>
      <b>Mac reader permissions</b>
      <span className="push"/>
      <button className="btn" disabled={disabled} onClick={()=>check()}>{busy?'Checking…':'Check Mac access'}</button>
    </div>
    {error?<p role="alert">Couldn’t confirm access. Check that Swift is available on this Mac and try again.</p>:
      busy?<p role="status">Checking permissions for this app. Respond to any request from macOS.</p>:access?
      <div role="status">
        <p><strong>{access.accessibility?'Accessibility allowed':'Accessibility needed'}</strong> · {chrome[access.chrome]}</p>
        <p>{access.accessibility?guide[access.chrome]:
          'Spool uses Accessibility to read the visible usage panel in Chrome. Review access for Spool in System Settings → Privacy & Security, then check again.'}</p>
        {!access.accessibility?<button className="btn" disabled={disabled} onClick={()=>check('accessibility')}>Request Accessibility</button>:
          access.chrome==='prompt'&&<button className="btn" disabled={disabled} onClick={()=>check('automation')}>Request Chrome automation</button>}
      </div>:
      <p>Check access for Claude, Grok and API grant pages. The check leaves your tabs and permissions unchanged.</p>}
  </section>
}
