import type { FullConfig, Location, Reporter, Suite, TestStep } from '@playwright/test/reporter'
import { relative, resolve, sep } from 'node:path'

// The list reporter contains the full diagnostic. The check's bounded report
// can lose the assertion between its first failure and the final summary.
// Keep only repository-relative fixture coordinates and known matcher names:
// no texts, locator arguments, snippets, values, stack traces or attachments.
const LIMIT=6
const matchers=/^Expect "(?:(?:poll|soft|not) )*(to(?:Be(?:Attached|Checked|CloseTo|Disabled|Editable|Empty|Enabled|Focused|GreaterThan(?:OrEqual)?|Hidden|InViewport|LessThan(?:OrEqual)?|Null|Truthy|Undefined|Visible)?|Contain(?:Equal|Text)?|Equal|Have(?:AccessibleDescription|AccessibleName|Attribute|CSS|Class|Count|JSProperty|Length|Property|Text|Title|URL|Value)|Match(?:Object)?|Pass|Throw))(?=[" ])/
function point(location:Location|undefined){
  if(!location)return
  const path=relative(resolve('tests'),location.file).split(sep).join('/')
  if(path.length>120||!/^([a-zA-Z0-9_-]+\/)*[a-zA-Z0-9_.-]+\.ts$/.test(path)||!Number.isSafeInteger(location.line)||location.line<1||!Number.isSafeInteger(location.column)||location.column<1)return
  return 'tests/'+path+':'+location.line+':'+location.column
}
function failedExpect(steps:TestStep[]):TestStep|undefined{
  for(const step of steps){
    // A successful enclosing step may have retried an assertion.
    if(!step.error)continue
    const nested=failedExpect(step.steps)
    if(nested)return nested
    if(step.category==='expect')return step
  }
}

export default class CheckEvidence implements Reporter{
  private suite?:Suite
  onBegin(_config:FullConfig,suite:Suite){this.suite=suite}
  async onExit(){
    // After the ordinary reporter's summary, so even a long parallel run
    // keeps these few lines in the unchanged check report's tail.
    const failures=this.suite?.allTests().filter(t=>t.outcome()==='unexpected')??[]
    for(const test of failures.slice(0,LIMIT)){
      const result=test.results.at(-1),step=failedExpect(result?.steps??[])
      const at=point(test.location)??'fixture location unavailable'
      const where=point(step?.location??result?.error?.location)
      const kind=step?(matchers.exec(step.title)?.[1]??'expect'):'failure'
      console.log('UI failure: '+at+'; '+kind+(where?' at '+where:'; assertion location unavailable'))
    }
    if(failures.length>LIMIT)console.log('UI failures omitted: '+(failures.length-LIMIT))
  }
}
