import { ShieldCheck } from 'lucide-react'
import { meterName } from './model'
import { useReport, type Report } from './useReport'
import type { App } from './useSpool'

type Permission='accessibility'|'automation'
type Status=Report&{accessibility:boolean;chrome:'allowed'|'prompt'|'denied'|'closed'|'ambiguous'|'unavailable'}
const chrome:Record<Status['chrome'],string>={
  allowed:'Chrome automation allowed',
  prompt:'Chrome needs your approval',
  denied:'Chrome automation denied',
  closed:'Chrome is closed',
  ambiguous:'More than one Chrome is running',
  unavailable:'Chrome status unavailable',
}
const guide:Record<Status['chrome'],string>={
  allowed:'Leave each usage page open in a Chrome window of its own.',
  prompt:'Spool finds and reloads the usage pages in Google Chrome. macOS asks you to allow it.',
  denied:'Switch on Google Chrome for Spool in System Settings, under Privacy & Security, Automation, then check again.',
  closed:'Open Google Chrome and check again.',
  ambiguous:'Quit all but one Google Chrome, then check again.',
  unavailable:'Check Google Chrome and try again.',
}

export const mac=navigator.platform.toLowerCase().includes('mac')
/** Which usage pages could be read here for this pool. A limit with a name of its own may come from any of them. */
export function readable(app:App){
  const {grokBinding,grantBindings}=app.session!
  const some=(name:RegExp)=>Object.entries(app.snapshot!.windows).some(([id,r])=>r.kind==='observed'&&(name.test(id)||meterName(id)===id))
  return {grok:mac&&(!!grokBinding||some(/^grok-/)),grants:mac&&(!!grantBindings?.openai||!!grantBindings?.anthropic||some(/-grant$/))}
}

export function MacAccess({app}:{app:App}){
  const {data,busy,error,load}=useReport<Status>(app,null)
  const disabled=busy||app.pendingOp
  const check=(request?:Permission)=>void load({op:'usageAccess',poolSha256:app.snapshot!.pool_sha256,...(request?{request}:{})})
  const access=!busy&&!error&&data
  return <section className="benefit" aria-label="Permissions on this Mac">
    <div className="benefitTop">
      <ShieldCheck size={17} aria-hidden/>
      <b>Permissions on this Mac</b>
      <span className="push"/>
      <button className="btn" disabled={disabled} onClick={()=>check()}>{busy?'Checking…':'Check permissions'}</button>
    </div>
    {error?<p role="alert">Could not check permissions. Spool has not confirmed access. Try checking again for this factory.</p>:
      busy?<p role="status">Checking. Answer macOS if it asks.</p>:access?
      <div role="status">
        <p><strong>{access.accessibility?'Accessibility allowed':'Accessibility needed'}</strong>, {chrome[access.chrome]}</p>
        <p>{access.accessibility?guide[access.chrome]:
          'Spool reads the page in Chrome with it. Allow Spool in System Settings, under Privacy & Security, Accessibility, then check again.'}</p>
        {!access.accessibility?<button className="btn" disabled={disabled} onClick={()=>check('accessibility')}>Request Accessibility</button>:
          access.chrome==='prompt'&&<button className="btn" disabled={disabled} onClick={()=>check('automation')}>Request Chrome automation</button>}
      </div>:
      <p>To read these pages in Chrome, Spool needs Accessibility and Automation. Checking changes nothing.</p>}
  </section>
}
