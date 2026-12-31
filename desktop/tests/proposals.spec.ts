import { createHash } from 'node:crypto'
import { join } from 'node:path'
import { type Page } from '@playwright/test'
import { expect, test, visit } from './app'
import type { Operation, Snapshot } from '../src/types'
import type { TeamReport } from '../src/Team'
import type { Packet, Review, Row } from '../src/ProposalReview'

const sha=(text:string)=>createHash('sha256').update(text).digest('hex')
const poolSha256=sha('pool'),token=sha('token'),id='repair-17',agent='peer_writer'
const offerSha256=sha('offer'),requestSha256=sha('request'),submissionSha256=sha('submission')
const scope={poolSha256,id},target={...scope,agent}
const list={op:'proposalList',poolSha256}
const packet:Packet={version:1,id,agent,request_sha256:requestSha256,role:'writer',goal:'Repair the HTML renderer.',
  writable:['src/view.ts'],files:{'src/view.ts':'export const greeting = "héllo";\n','README.md':'<b data-private>Literal markup</b>\n'}}
const patch='diff --git a/src/view.ts b/src/view.ts\n--- a/src/view.ts\n+++ b/src/view.ts\n@@ -1 +1 @@\n-hi\n+<script data-untrusted>héllo</script>\n'
const now=Math.floor(Date.now()/1000)
function row(status:Row['status'],source:Row['source']='mcp'):Row{
  return {id,agent,status,created_at:now-90,request_sha256:requestSha256,close_sha256:sha('close-'+status),
    ...(status==='offered'?{}:{source,submission_sha256:submissionSha256})}
}
function review(r:Row,diff:string):Review{
  if(r.status!=='submitted'&&r.status!=='verified'&&r.status!=='failed')throw Error('Invalid test review')
  return {pool_sha256:poolSha256,id,agent,status:r.status,source:r.source!,submission_sha256:submissionSha256,
    input_sha256:sha('inputs'),definition_sha256:sha('definition'),request_sha256:requestSha256,
    review_sha256:sha('review-'+r.status),candidate_sha256:sha('candidate'),patch_sha256:sha(diff),patch:diff,
    verify:['python3','checks/verify.py','file name','--limit=2'],timeout_ms:25_000,
    guards:[{verify:['python3','checks/lint.py','--strict\u202e'],timeout_ms:9000}],
    verify_files:{'checks/verify.py':sha('verifier'),'checks/lint.py':sha('guard')},
    verify_failure_line:r.status==='failed'?'Assertion failed at line 17':null}
}

async function factory(page:Page,options:{status?:Row['status'];trusted?:boolean;shared?:boolean;verifiedSample?:Review}={}){
  await page.clock.install({time:now*1000})
  const sample=options.verifiedSample
  const snapshot:Snapshot={
    pool_sha256:poolSha256,as_of:now,all_in:false,live:false,status:'ok',message:'',next:'',pending_reservations:0,
    windows:{},collectors:{},disabled_workers:{},mix:{calls:{}},
    workers:{},actions:{},eligible_actions:{},groups:{},
    queue:{counts:{},all_counts:{},units:0,consumer_active:false,stopping:false,paused:false,
      other_pool_pending:0,unreadable:0,ready_plans:0,last_verified_at:null,jobs:[]},
  }
  const team:TeamReport={version:1,pool_sha256:poolSha256,enabled:true,share_all:options.shared??true,revision:8,
    agents:[
      {id:'operator',provider:'spool',role:'human',channel:'desktop',pending:0},
      {id:'leader',provider:'spool',role:'leader',channel:'leader',pending:0},
      {id:sample?.agent??agent,provider:'anthropic',role:'worker',channel:'mcp',pending:0},
      {id:'cli_writer',provider:'openai',role:'worker',channel:'cli',pending:0},
    ],memories:[],messages:[]}
  const calls:Operation[]=[],copies:string[]=[],errors:string[]=[]
  const entry=sample?{...row('verified'),id:sample.id,agent:sample.agent}:options.status?row(options.status):null
  const fixture={entry,diff:sample?.patch??patch,cancel:false,tamper:'',outcome:'verified',saveGate:null as Promise<void>|null}
  page.on('pageerror',e=>errors.push(e.message))
  await page.exposeFunction('copyFixture',(value:string)=>copies.push(value))
  await page.exposeFunction('proposalFixture',(frame:{token:string;request:Operation})=>{
    const r=frame.request
    if(r.op==='bootstrap')return {name:'Example',file:'/example/pool.json',token,
      access:{trusted:options.trusted??true,allIn:false,autoRefresh:false}}
    if(r.op==='catalog')return {open:0,covered:0,challenges:[]}
    if(r.op==='outside')return {on:false,sessions:[]}
    if(frame.token!==token)errors.push('Wrong factory')
    if(r.op==='history')return {turns:[],unreadable:0}
    if(r.op==='snapshot'&&!r.refresh)return snapshot
    if(r.op==='team')return team
    calls.push(r)
    const {entry,tamper}=fixture
    switch(r.op){
      case 'proposalList':
        if(tamper==='list')throw Error('Unavailable')
        return {pool_sha256:poolSha256,proposals:entry?[entry]:[]}
      case 'chooseProposal':return fixture.cancel?null:{pool_sha256:poolSha256,offer_sha256:offerSha256,request:packet}
      case 'shareProposal':return fixture.entry=row('offered')
      case 'proposalRequest':return tamper==='packet'?{...packet,private_note:'never copy'}:packet
      case 'importProposal':
        if(tamper==='answer')throw Error('the answer edits a file outside writable')
        return fixture.cancel?null:fixture.entry=row('submitted','file')
      case 'reviewProposal':{
        const receipt=sample??review(entry!,fixture.diff)
        if(tamper==='submission')receipt.submission_sha256=sha('wrong')
        if(tamper==='diff')receipt.patch+='not reviewed'
        return receipt
      }
      case 'verifyProposal':
        if(fixture.outcome==='busy')throw Error('Verification could not start')
        if(fixture.outcome==='interrupted'){
          fixture.entry=row('checking')
          throw Error('Private verifier output')
        }
        fixture.entry=row(fixture.outcome==='failed'?'failed':'verified',entry!.source)
        return fixture.outcome!=='failed'?fixture.entry:{...fixture.entry,reason:'check_failed',
          why:'The check does not pass on the new files.',output:'line one\nmean of nothing is 1'}
      case 'proposalPatch':return {id:entry!.id,patch:tamper==='patch'?'other bytes':fixture.diff,patch_sha256:sha(fixture.diff)}
      case 'saveProposalPacket':
      case 'saveProposalPatch':{
        if(fixture.cancel)return null
        if(tamper==='save-error')throw Error('Private destination /private/example/data.patch')
        const text=r.op==='saveProposalPatch'?fixture.diff:JSON.stringify(packet,null,2)+'\n'
        const receipt={bytes:tamper==='bytes'?text.length:Buffer.byteLength(text),
          sha256:tamper==='hash'?sha('other bytes'):tamper==='malformed'?'invalid':sha(text)}
        return fixture.saveGate?fixture.saveGate.then(()=>receipt):receipt
      }
      case 'closeProposal':return fixture.entry=row('closed',entry!.source)
      default:errors.push(r.op);return null
    }
  })
  await page.addInitScript(()=>{
    const shell=window as unknown as {proposalFixture:(frame:unknown)=>Promise<unknown>;copyFixture:(value:string)=>Promise<number>}
    Object.defineProperty(navigator,'clipboard',{value:{writeText:(value:string)=>shell.copyFixture(value)}})
    Object.defineProperty(window,'__TAURI_INTERNALS__',{value:{invoke:(cmd:string,frame:unknown)=>{
      if(cmd!=='dispatch')throw Error('Unexpected command')
      return shell.proposalFixture(frame)
    }}})
  })
  await page.goto('/')
  const button=(name:string)=>page.getByRole('button',{name,exact:true})
  await visit(page,'Shared memory')
  if(options.trusted!==false)await expect(page.getByRole('region',{name:'Team workspace'})).toBeVisible()
  expect(calls).toEqual([])
  const view=page.getByRole('region',{name:'Code proposals'})
  if(options.trusted!==false&&team.share_all){
    await button('Code proposals').click()
    await expect(view).toBeVisible()
    await expect(button('New proposal')).toBeEnabled()
    expect(calls).toEqual([list])
  }
  return {button,view,fixture,calls,copies,errors,team,dialog:page.getByRole('dialog')}
}

test('offer only reviewed files to a registered agent and import exactly one response',async({page})=>{
  const {button,fixture,dialog,view,calls,copies,errors}=await factory(page)
  await expect(view).toContainText('No proposals yet')
  await button('New proposal').click()
  await expect(dialog.getByRole('option')).toHaveText(['Choose an agent',agent,'cli_writer'])
  await dialog.getByLabel('Agent').selectOption(agent)
  for(const value of ['-leading','bad id','a'.repeat(65)]){
    await dialog.getByLabel('Proposal ID').fill(value)
    await expect(button('Choose mission')).toBeDisabled()
  }
  await dialog.getByLabel('Proposal ID').fill(id)
  fixture.cancel=true
  await button('Choose mission').click()
  await expect(button('Choose mission')).toBeEnabled()
  fixture.cancel=false
  await button('Choose mission').click()
  await expect(dialog).toContainText(packet.goal)
  const files=dialog.locator('.proposalFiles summary')
  await expect(files).toHaveCount(2)
  await expect(files.first()).toContainText('Writable')
  await expect(files.last()).toContainText('Read only')
  await files.last().click()
  await dialog.getByText(/Proposal identifiers/).click()
  await expect(dialog).toContainText(offerSha256)
  await expect(dialog).toContainText(requestSha256)
  await expect(dialog.getByText('<b data-private>Literal markup</b>')).toBeVisible()
  await expect(dialog.locator('[data-private]')).toHaveCount(0)
  // The exact file stays in the review. Its reading view is only for comfort.
  await dialog.getByRole('button',{name:'Open reading view'}).click()
  const readme=page.getByRole('dialog',{name:'README.md'})
  await expect(readme.locator('p')).toHaveText('<b data-private>Literal markup</b>')
  await page.keyboard.press('Escape')
  await expect(readme).toHaveCount(0)
  await expect(button('Share locally')).toBeDisabled()
  await expect(button('Copy packet JSON')).toHaveCount(0)
  await expect(button('Save packet')).toHaveCount(0)
  await dialog.getByRole('checkbox').check()
  await button('Share locally').click()
  await expect(dialog).toContainText('--agent '+agent+' --proposal '+id+' --contribute')
  await expect(dialog).toContainText('The team inbox stays separate')
  await expect(dialog).toContainText('Shared locally')
  expect(copies).toEqual([])
  await button('Copy packet JSON').click()
  await expect(dialog).toContainText('Packet JSON copied')
  expect(JSON.parse(copies[0])).toEqual(packet)
  await button('Done').click()
  await button('Open packet').click()
  await dialog.getByText('Response format').click()
  await expect(dialog).toContainText('full replacement text')
  fixture.cancel=true
  await button('Import response').click()
  await expect(button('Import response')).toBeEnabled()
  fixture.cancel=false
  await button('Import response').click()
  await expect(view).toContainText('Response imported')
  await expect(view).toContainText('Response file')
  await expect(button('Review diff')).toBeEnabled()
  await expect(button('Run local verification')).toHaveCount(0)
  const choose={op:'chooseProposal',...target},receive={op:'importProposal',...target,requestSha256}
  expect(calls).toEqual([list,choose,choose,{op:'shareProposal',...target,offerSha256},list,
    {op:'proposalRequest',...target},receive,receive,list])
  expect(copies).toHaveLength(1)
  expect(errors).toEqual([])
})

for(const theme of ['light','dark'] as const){
  test('review an MCP response, verify once and copy only a checked patch in '+theme,async({page})=>{
    await page.emulateMedia({colorScheme:theme})
    if(theme==='dark')await page.setViewportSize({width:670,height:580})
    const {button,view,dialog,fixture,calls,copies,errors}=await factory(page,{status:'offered'})
    fixture.entry=row('submitted')
    await button('Refresh proposals').click()
    await expect(view).toContainText('Submitted')
    await expect(view).toContainText('MCP')
    await expect(view).not.toContainText('héllo')
    await button('Review diff').click()
    await expect(dialog).toContainText('isolated sandbox')
    const diff=dialog.getByRole('region',{name:'Proposed Git patch'})
    expect(await diff.locator('pre').textContent()).toBe(patch)
    await expect(diff.locator('[data-untrusted]')).toHaveCount(0)
    await expect(dialog).toContainText('python3 checks/verify.py "file name" --limit=2')
    await expect(dialog).toContainText('"--strict\ufffd"')
    await expect(dialog).toContainText('at most 25s')
    await expect(dialog).toContainText('at most 9s')
    await expect(dialog).toContainText(sha('guard'))
    await expect(dialog).toContainText(sha('verifier'))
    await expect(dialog).toContainText(sha('review-submitted'))
    await expect(dialog).toContainText(sha('definition'))
    await expect(dialog).toContainText(sha('inputs'))
    await expect(dialog).toContainText(requestSha256)
    await expect(button('Copy verified patch')).toHaveCount(0)
    await expect(button('Save verified patch')).toHaveCount(0)
    await expect(button('Run local verification')).toBeDisabled()
    expect(await dialog.evaluate(d=>d.scrollWidth-d.clientWidth)).toBeLessThanOrEqual(1)
    if(process.env.SPOOL_TEST_SHOTS)await page.screenshot({path:process.env.SPOOL_TEST_SHOTS+'/proposal-'+theme+'.png'})
    expect(calls).toEqual([list,list,{op:'reviewProposal',...scope}])
    await dialog.getByRole('checkbox').check()
    await button('Run local verification').click()
    await expect(view).toContainText('Checks passed')
    await button('Review diff').click()
    await expect(dialog).toContainText('Local checks passed')
    await expect(button('Run local verification')).toHaveCount(0)
    expect(copies).toEqual([])
    await button('Copy verified patch').click()
    await expect(dialog).toContainText('Verified patch copied')
    expect(copies).toEqual([patch])
    await button('Done').click()
    await button('Close proposal '+id).click()
    await expect(dialog).toContainText('cannot be recalled')
    await button('Cancel').click()
    expect(fixture.entry.status).toBe('verified')
    await button('Close proposal '+id).click()
    await button('Close proposal').click()
    await expect(view).toContainText('Proposal closed')
    await expect(button('Review diff')).toHaveCount(0)
    expect(calls.slice(3)).toEqual([
      {op:'verifyProposal',...scope,reviewSha256:sha('review-submitted')},list,{op:'reviewProposal',...scope},
      {op:'proposalPatch',...scope,reviewSha256:sha('review-verified')},
      {op:'closeProposal',...scope,closeSha256:sha('close-verified')},list])
    expect(errors).toEqual([])
  })
}

test.describe('Verified proposal example',()=>{
  test.use({viewport:{width:1024,height:940},deviceScaleFactor:2})
  test('a checked Python fix is ready to copy without running another command',async({page})=>{
    const diff=[
      'diff --git a/src/pagination.py b/src/pagination.py',
      '--- a/src/pagination.py',
      '+++ b/src/pagination.py',
      '@@ -1,3 +1,5 @@',
      ' def page_count(total: int, page_size: int) -> int:',
      '     """Count pages, including a partial final page."""',
      '-    return total // page_size',
      '+    if page_size < 1:',
      '+        raise ValueError("page_size must be positive")',
      '+    return (total + page_size - 1) // page_size',
      '',
    ].join('\n')
    const checks=[
      'import unittest',
      'from src.pagination import page_count',
      '',
      'class PaginationTests(unittest.TestCase):',
      '    def test_page_counts(self):',
      '        self.assertEqual(page_count(0, 10), 0)',
      '        self.assertEqual(page_count(20, 10), 2)',
      '        self.assertEqual(page_count(21, 10), 3)',
      '        with self.assertRaises(ValueError):',
      '            page_count(21, 0)',
      '',
    ].join('\n')
    const sample:Review={...review(row('verified'),diff),id:'count-partial-pages',agent:'python-writer',
      verify:['python3','-m','unittest','discover','-s','tests'],timeout_ms:10_000,
      guards:[{verify:['python3','-m','py_compile','src/pagination.py'],timeout_ms:5000}],
      verify_files:{'tests/test_pagination.py':sha(checks)}}
    const {button,dialog,calls,copies,errors}=await factory(page,{verifiedSample:sample})
    await button('Review diff').click()
    await expect(dialog).toContainText('Local checks passed')
    await expect(button('Copy verified patch')).toBeEnabled()
    await expect(button('Save verified patch')).toBeEnabled()
    await expect(dialog).toContainText('exact line endings')
    await expect(button('Run local verification')).toHaveCount(0)
    expect(await dialog.getByRole('region',{name:'Proposed Git patch'}).locator('pre').textContent()).toBe(diff)
    await expect(dialog).toContainText(sha(checks))
    expect(calls).toEqual([list,{op:'reviewProposal',poolSha256,id:sample.id}])
    expect(copies).toEqual([])
    expect(errors).toEqual([])
    if(process.env.SPOOL_TEST_SHOTS)await page.screenshot({
      path:join(process.env.SPOOL_TEST_SHOTS,'proposal-verified.png'),animations:'disabled',
    })
  })
})

test('verification that never started needs an explicit refresh, fresh review and new approval',async({page})=>{
  const {button,view,fixture,dialog,calls,errors}=await factory(page,{status:'submitted'})
  const checks=()=>calls.filter(c=>c.op==='verifyProposal')
  fixture.outcome='busy'
  await button('Review diff').click()
  await dialog.getByRole('checkbox').check()
  await button('Run local verification').click()
  await expect(view).toContainText('Result unconfirmed')
  await expect(view).toContainText('Submitted')
  // No check has run, so the reason is Spool's own.
  await expect(view).toContainText('Spool says: Verification could not start')
  // The failure handler's automatic status read does not release the hold.
  await button('Review diff').click()
  await expect(dialog).toContainText('Check already requested')
  await expect(button('Run local verification')).toHaveCount(0)
  await button('Done').click()
  fixture.tamper='list'
  await button('Refresh proposals').click()
  await expect(view).toContainText('Proposal metadata unavailable')
  await expect(button('Review diff')).toHaveCount(0)
  fixture.tamper=''
  fixture.outcome='verified'
  await button('Refresh proposals').click()
  await button('Review diff').click()
  await expect(dialog.getByRole('checkbox')).not.toBeChecked()
  await expect(button('Run local verification')).toBeDisabled()
  expect(checks()).toHaveLength(1)
  await dialog.getByRole('checkbox').check()
  await button('Run local verification').click()
  await expect(view).toContainText('Checks passed')
  expect(checks()).toEqual(Array(2).fill({op:'verifyProposal',...scope,reviewSha256:sha('review-submitted')}))
  expect(errors).toEqual([])
})

test('a response that is refused says why, and nothing else about it changes',async({page})=>{
  const {button,view,fixture,dialog,errors}=await factory(page,{status:'offered'})
  fixture.tamper='answer'
  await button('Open packet').click()
  await dialog.getByRole('button',{name:/^Import/}).click()
  await expect(view.getByRole('alert')).toHaveText('The response was not imported: the answer edits a file outside writable')
  await expect(view).toContainText('Offered')
  fixture.tamper=''
  await button('Open packet').click()
  await dialog.getByRole('button',{name:/^Import/}).click()
  await expect(view).toContainText('Response imported')
  await expect(view.getByRole('alert')).toHaveCount(0)
  expect(errors).toEqual([])
})

for(const outcome of ['failed','interrupted']){
  test(outcome+' verification cannot be retried or copied',async({page})=>{
    const {button,view,fixture,dialog,calls,copies,errors}=await factory(page,{status:'submitted'})
    fixture.outcome=outcome
    await button('Review diff').click()
    await dialog.getByRole('checkbox').check()
    await button('Run local verification').click()
    if(outcome==='failed'){
      await expect(view).toContainText('Verification failed. The check does not pass on the new files.')
      await expect(view.locator('pre')).toHaveText('line one\nmean of nothing is 1')
      await button('Review diff').click()
      await expect(dialog).toContainText('Assertion failed at line 17')
      await button('Done').click()
    }else{
      await expect(view).toContainText('Result unconfirmed')
      await expect(view).toContainText('Checking')
      await expect(view).not.toContainText('Private verifier')
      await expect(button('Review diff')).toHaveCount(0)
    }
    await button('Refresh proposals').click()
    await expect(button('New proposal')).toBeEnabled()
    if(outcome==='failed'){
      await button('Review diff').click()
      await expect(dialog).toContainText('Verification failed')
    }else{
      await expect(view).toContainText('Checking')
      await expect(button('Review diff')).toHaveCount(0)
    }
    await expect(button('Run local verification')).toHaveCount(0)
    await expect(button('Copy verified patch')).toHaveCount(0)
    await expect(button('Save verified patch')).toHaveCount(0)
    expect(calls.filter(c=>c.op==='verifyProposal')).toHaveLength(1)
    expect(copies).toEqual([])
    expect(errors).toEqual([])
  })
}

test('save packet opens one picker at a time and keeps cancellation local to the dialog',async({page})=>{
  const {button,fixture,dialog,calls,copies,errors}=await factory(page,{status:'offered'})
  const save=button('Save packet')
  const request={op:'saveProposalPacket',...target,requestSha256}
  await button('Open packet').click()
  await expect(save).toBeEnabled()
  await expect(button('Save verified patch')).toHaveCount(0)
  fixture.cancel=true
  await save.dblclick()
  await expect(dialog).toContainText('Save canceled.')
  expect(calls).toEqual([list,{op:'proposalRequest',...target},request])
  fixture.cancel=false
  let release!:()=>void
  fixture.saveGate=new Promise<void>(done=>{release=done})
  try{
    await save.evaluate((b:HTMLButtonElement)=>{b.click();b.click()})
    await expect(save).toBeDisabled()
    await expect(button('Import response')).toBeDisabled()
    await expect(button('Copy packet JSON')).toBeDisabled()
  }finally{release()}
  const text=JSON.stringify(packet,null,2)+'\n'
  expect(sha(text)).not.toBe(requestSha256)
  await expect(dialog).toContainText('Packet saved, '+Buffer.byteLength(text)+' bytes')
  await expect(save).toBeEnabled()
  fixture.saveGate=null
  fixture.tamper='malformed'
  await save.click()
  await expect(dialog).toContainText('Save unconfirmed')
  await expect(dialog).not.toContainText('Packet saved')
  expect(calls).toEqual([list,{op:'proposalRequest',...target},request,request,request])
  expect(copies).toEqual([])
  expect(errors).toEqual([])
})

test('save verified patch pins each export, including UTF-8 and original CRLF bytes',async({page})=>{
  const {button,fixture,dialog,calls,copies,errors}=await factory(page,{status:'verified'})
  fixture.diff=patch.replaceAll('\n','\r\n')
  const save=button('Save verified patch')
  const request={op:'saveProposalPatch',...scope,reviewSha256:sha('review-verified')}
  await button('Review diff').click()
  await expect(save).toBeEnabled()
  await expect(button('Save packet')).toHaveCount(0)
  await expect(dialog).toContainText('exact line endings')
  const message='Verified patch saved, '+Buffer.byteLength(fixture.diff)+' bytes'
  await save.click()
  await expect(dialog).toContainText(message)
  fixture.cancel=true
  await save.click()
  await expect(dialog).toContainText('Save canceled.')
  await expect(dialog).not.toContainText(message)
  fixture.cancel=false
  for(const defect of ['bytes','hash','save-error']){
    fixture.tamper=defect
    await save.click()
    await expect(save).toBeEnabled()
    await expect(dialog).toContainText('Save unconfirmed')
    await expect(dialog).not.toContainText('/private/')
    await expect(dialog).not.toContainText(message)
  }
  fixture.tamper=''
  await save.click()
  await expect(dialog).toContainText(message)
  await expect(button('Copy verified patch')).toBeEnabled()
  expect(calls).toEqual([list,{op:'reviewProposal',...scope},...Array(6).fill(request)])
  expect(copies).toEqual([])
  expect(errors).toEqual([])
})

test('refuse unknown packet fields, mismatched submissions, corrupt reviews and altered exports',async({page})=>{
  const {button,view,fixture,dialog,copies,errors}=await factory(page,{status:'offered'})
  fixture.tamper='packet'
  await button('Open packet').click()
  await expect(view).toContainText('Result unconfirmed')
  await expect(view).not.toContainText('never copy')
  await expect(dialog).toHaveCount(0)
  fixture.entry=row('verified')
  await button('Refresh proposals').click()
  for(const defect of ['submission','diff']){
    fixture.tamper=defect
    await button('Review diff').click()
    await expect(view).toContainText('Result unconfirmed')
    await expect(dialog).toHaveCount(0)
  }
  fixture.tamper='patch'
  fixture.diff=patch+'+line\n'.repeat(4500)+'+final\n'
  await button('Review diff').click()
  await expect(dialog.getByRole('region',{name:'Proposed Git patch'})).toContainText('+final')
  await button('Copy verified patch').click()
  await expect(dialog).toHaveCount(0)
  await expect(view).toContainText('Result unconfirmed')
  expect(copies).toEqual([])
  expect(errors).toEqual([])
})

test('revoking shared access discards an open proposal and its confirmation',async({page})=>{
  const {team,button,dialog,calls}=await factory(page,{status:'submitted'})
  await button('Review diff').click()
  await dialog.getByRole('checkbox').check()
  team.share_all=false
  team.revision++
  await page.clock.fastForward(11000)
  await expect(dialog).toHaveCount(0)
  await expect(button('Code proposals')).toHaveCount(0)
  expect(calls).toEqual([list,{op:'reviewProposal',...scope}])
})

test('clipboard denial exposes only the exact requested packet or verified bytes for manual copy',async({page})=>{
  const {button,fixture,copies,calls}=await factory(page,{status:'offered'})
  await page.evaluate(()=>{navigator.clipboard.writeText=async()=>{throw Error('Clipboard denied')}})
  await button('Open packet').click()
  await button('Copy packet JSON').click()
  const text=page.getByLabel('Packet JSON for manual copy')
  await expect(text).toHaveValue(JSON.stringify(packet,null,2))
  await expect(text).toBeFocused()
  await button('Done').click()
  await expect(text).toHaveCount(0)
  fixture.entry=row('verified')
  await button('Refresh proposals').click()
  await button('Review diff').click()
  await button('Copy verified patch').click()
  await expect(page.getByLabel('Verified patch for manual copy')).toHaveValue(patch)
  expect(copies).toEqual([])
  expect(calls.at(-1)).toEqual({op:'proposalPatch',...scope,reviewSha256:sha('review-verified')})
})

for(const options of [{trusted:false},{shared:false}]){
  test('code proposals stay unavailable with '+JSON.stringify(options),async({page})=>{
    const {calls,button,errors}=await factory(page,options)
    await expect(button('Code proposals')).toHaveCount(0)
    if(options.shared===false)await expect(page.getByText(/Connect a teammate with MCP setup/)).toBeVisible()
    expect(calls).toEqual([])
    expect(errors).toEqual([])
  })
}
