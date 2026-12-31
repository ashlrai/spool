import { expect } from '@playwright/test'
import { readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import type { BrowserContext, Page } from '@playwright/test'
import { visit } from './app'
import { answer, createFleet, test } from './native'
import type { History } from '../src/types'

const shot=(page:Page,name:string)=>process.env.SPOOL_TEST_SHOTS?
  page.screenshot({path:join(process.env.SPOOL_TEST_SHOTS,name+'.png')}):Promise.resolve()
// In WebKit a click may always copy, so it has no permission to write.
const clipboard=(context:BrowserContext)=>context.grantPermissions(
  context.browser()!.browserType().name()==='webkit'?['clipboard-read']:['clipboard-read','clipboard-write'])
const copied=(page:Page)=>page.evaluate(()=>navigator.clipboard.readText())

const review=`# Retry review

The queue now retries a lost call **once**, and only after its reservation settles. I read \`src/queue.rs\` and \`src/store.rs\` against the [retry rules](https://example.com/docs/retry) and ran the suite twice.

## Findings

1. **A second consumer can win the race.** \`claim\` reads the lease and writes it in two steps.
   - Hold the lock across both, as \`settle\` already does.
   - The test in [queue.rs:214](src/queue.rs#L214) passes only because it sleeps.
2. The backoff doubles without a limit, so a job can wait *hours* after a short outage.

> A held reservation still counts against the budget. That is right, and worth a comment.

## Fix

\`\`\`rust
let lease = store.lock(&job)?;
if lease.expired(now) {
    lease.renew(now + backoff(attempt).min(MAX_WAIT))?;
}
\`\`\`

| Check | Before | After |
|:--|--:|--:|
| Lost calls retried | 0 | 1 |
| Longest wait | 4 h 16 min | 5 min |
| Suite | 212 passed | 214 passed |

## Flow

\`\`\`mermaid
graph LR
  Lost --> Settled --> Retried
\`\`\`

## Before you merge

- [x] Unit tests for the lease
- [x] The suite passes on Linux and macOS
- [ ] A note in the changelog

<script>window.ran=true</script> <img src=x onerror="window.ran=true"> [Run me](javascript:window.ran=true)
`

test('a reply reads as a document, and nothing in it can run',async({page,native,context})=>{
  await clipboard(context)
  createFleet(native.root)
  writeFileSync(join(native.root,'answer.md'),review)
  await native.trust()
  await native.load(page)
  await page.getByLabel('Message the leader').fill('Is the retry change safe to merge?')
  await page.getByRole('button',{name:'Send message'}).click()
  const reply=page.locator('.answer')
  await expect(reply.getByRole('heading',{name:'Retry review'})).toBeVisible()
  await expect(reply.getByRole('listitem').filter({hasText:'The backoff doubles'}).locator('em')).toHaveText('hours')
  await expect(reply.getByRole('row',{name:'Longest wait 4 h 16 min 5 min'})).toBeVisible()
  await expect(reply.getByRole('img',{name:'Done'})).toHaveCount(2)
  await expect(reply.getByRole('img',{name:'To do'})).toHaveCount(1)
  await expect(reply).not.toContainText('**')
  await expect(reply).not.toContainText('```')

  // Markup from an agent is shown, and only web addresses become links.
  await expect(reply).toContainText('<script>window.ran=true</script> <img src=x onerror="window.ran=true">')
  await expect(reply.locator('script, img, [href], [onerror]')).toHaveCount(0)
  await reply.getByText('Run me').click()
  await expect(reply.getByRole('button',{name:'Run me'})).toHaveCount(0)
  expect(await page.evaluate(()=>'ran' in window)).toBe(false)
  await expect(reply.getByText('queue.rs:214')).toHaveAttribute('title','src/queue.rs#L214')
  await reply.getByRole('button',{name:'retry rules'}).press('Enter')
  await expect(page.locator('.toast')).toContainText('Copied')
  expect(await copied(page)).toBe('https://example.com/docs/retry')
  await reply.getByRole('button',{name:'Copy code'}).last().click()
  expect(await copied(page)).toBe('graph LR\n  Lost --> Settled --> Retried')
  await expect(reply.getByRole('button',{name:'Copied'})).toHaveCount(1)
  await page.locator('.thread').evaluate(e=>e.scrollTo(0,0))
  await shot(page,'markdown-reply')
})

test('a line for each plan stays a line, and wrapped text flows',async({page,native})=>{
  createFleet(native.root)
  const plans=['First plan: 10% of the weekly limit is left, and it starts over in two days. '+'What is unused then is lost. '.repeat(2).trim(),
    'Second plan: 36% of the weekly limit is left, and it starts over in four days.','Third plan: off.']
  const wrapped=['This text was wrapped by hand at about eighty letters, as an editor does it,','so its lines are one sentence and flow together.']
  writeFileSync(join(native.root,'answer.md'),plans.join('\n')+'\n\n'+wrapped.join('\n'))
  await native.trust()
  await native.load(page)
  await page.getByLabel('Message the leader').fill('What is left?')
  await page.getByRole('button',{name:'Send message'}).click()
  const parts=page.locator('.answer p')
  await expect(parts.first().locator('br')).toHaveCount(2)
  await expect(parts.nth(1)).toHaveText(wrapped.join(' '))
  await expect(parts.nth(1).locator('br')).toHaveCount(0)
})

test('a long reply opens in a reading view with an outline',async({page,native,context})=>{
  await clipboard(context)
  createFleet(native.root)
  writeFileSync(join(native.root,'answer.md'),review)
  await native.trust()
  await native.load(page)
  await page.getByLabel('Message the leader').fill('Is the retry change safe to merge?')
  await page.getByRole('button',{name:'Send message'}).click()
  const open=page.getByRole('button',{name:'Open reading view'})
  await open.focus()
  await page.keyboard.press('Enter')
  const view=page.getByRole('dialog',{name:'Reply from Worker local, model not recorded'})
  const text=view.getByRole('document')
  await expect(text).toBeFocused()
  await shot(page,'markdown-reading')

  // Count the characters on each full line of the first paragraph.
  const lines=await text.locator('.md>p').first().evaluate(p=>{
    const range=document.createRange(), found=new Map<number,number>()
    for(const walk=document.createTreeWalker(p,NodeFilter.SHOW_TEXT);walk.nextNode();){
      const node=walk.currentNode as Text
      for(let i=0;i<node.length;i++){
        range.setStart(node,i);range.setEnd(node,i+1)
        const line=Math.round(range.getBoundingClientRect().bottom/12)
        found.set(line,(found.get(line)??0)+1)
      }
    }
    return [...found.values()].slice(0,-1)
  })
  expect(lines.length).toBeGreaterThan(1)
  for(const n of lines){expect(n).toBeGreaterThan(55);expect(n).toBeLessThan(80)}

  const outline=view.getByRole('navigation',{name:'Outline'}).getByRole('button')
  await expect(outline).toHaveText(['Retry review','Findings','Fix','Flow','Before you merge'])
  await expect(outline.first()).toHaveAttribute('aria-current','true')
  await outline.filter({hasText:'Flow'}).click()
  await expect(view.getByRole('heading',{name:'Flow'})).toBeFocused()
  await expect(view.getByRole('heading',{name:'Flow'})).toBeInViewport()
  await expect(outline.filter({hasText:'Flow'})).toHaveAttribute('aria-current','true')
  await text.evaluate(e=>e.scrollTo(0,0))
  await expect(outline.first()).toHaveAttribute('aria-current','true')
  await text.evaluate(e=>e.scrollTo(0,e.scrollHeight))
  await expect(outline.last()).toHaveAttribute('aria-current','true')
  await shot(page,'markdown-reading-end')
  await view.getByRole('button',{name:'Copy Markdown'}).click()
  await expect(view.getByRole('button',{name:'Copied'})).toBeVisible()
  expect(await copied(page)).toBe(review)

  // Shortcuts for the app behind it wait, and focus returns to where it was.
  await page.keyboard.press('ControlOrMeta+k')
  await expect(page.getByRole('dialog')).toHaveCount(1)
  await page.keyboard.press('Escape')
  await expect(view).toHaveCount(0)
  await expect(open).toBeFocused()

  await page.getByRole('button',{name:'Switch theme'}).click()
  await shot(page,'markdown-reply-dark')
  await open.click()
  await shot(page,'markdown-reading-dark')
  for(const theme of ['dark','light']){
    await page.setViewportSize({width:700,height:900})
    await expect(view.getByRole('navigation',{name:'Outline'})).toBeVisible()
    expect(await text.evaluate(e=>e.scrollWidth-e.clientWidth)).toBe(0)
    const above=(await view.getByRole('navigation').boundingBox())!, below=(await view.getByRole('heading',{name:'Retry review'}).boundingBox())!
    expect(above.y+above.height).toBeLessThan(below.y)
    await shot(page,'markdown-reading-700-'+theme)
    // The panel behind stays open when only the reading view is dismissed.
    await page.keyboard.press('Escape')
    await expect(page.getByRole('complementary',{name:'Leader'})).toBeVisible()
    await page.locator('.thread').evaluate(e=>e.scrollTo(0,0))
    await shot(page,'markdown-reply-700-'+theme)
    if(theme==='light')break
    await page.setViewportSize({width:1440,height:930})
    await page.getByRole('button',{name:'Switch theme'}).click()
    await open.click()
  }
})

test('reading view names the model recorded on a historical reply',async({page,native})=>{
  createFleet(native.root)
  await native.trust()
  await native.load(page)
  const history:History={unreadable:0,turns:[{id:'recorded-reply',message:'Recorded review',answer:review,at:Math.floor(Date.now()/1000),
    writer:'local',status:'verified',action:null,units:1,handoffs:0,resume:null,
    uses:{name:'Recorded model B',words:'Recorded model B',exact:true,fast:false}}]}
  await answer(page,'history',history)
  await page.getByRole('button',{name:'Reload conversation'}).click()
  await page.getByRole('button',{name:'Open reading view'}).click()
  const view=page.getByRole('dialog',{name:'Reply from Recorded model B'})
  await expect(view.getByRole('document')).toBeFocused()
  await expect(view.getByRole('navigation',{name:'Outline'}).getByRole('button')).toHaveText(['Retry review','Findings','Fix','Flow','Before you merge'])
})

test('a goal and a shared memory are formatted, each in its own dialog',async({page,native})=>{
  createFleet(native.root)
  const mission=JSON.parse(readFileSync(join(native.root,'mission.json'),'utf8'))
  writeFileSync(join(native.root,'mission.json'),JSON.stringify({...mission,goal:'Replace the value in `value.txt`.\n\n- Keep the **newline**\n- Pass both checks'}))
  native.cli('queue','add','mission.json','--id','goal-job')
  native.cli('team','init')
  native.input({text:'## Decision\n\nUse **one** store.\n\n'+'The second store cost more than it saved. '.repeat(40)},'team','remember','--agent','operator','--id','store-choice','--audience','local')
  await native.trust()
  await native.load(page)
  await visit(page,'Queue')
  await page.locator('table.jobs button',{hasText:'goal-job'}).click()
  const goal=page.getByRole('dialog').locator('.statement')
  await expect(goal.getByRole('listitem')).toHaveText(['Keep the newline','Pass both checks'])
  await expect(goal.locator('code')).toHaveText('value.txt')
  await expect(goal.getByRole('button',{name:'Open reading view'})).toHaveCount(0)
  await shot(page,'markdown-goal')
  await page.keyboard.press('Escape')

  await visit(page,'Shared memory')
  await page.getByRole('button',{name:'Read memory store-choice'}).click()
  const memory=page.getByRole('dialog',{name:'Project memory'})
  await expect(memory.getByRole('heading',{name:'Decision'})).toBeVisible()
  await shot(page,'markdown-memory')
  await memory.getByRole('button',{name:'Open reading view'}).click()
  await expect(page.getByRole('document',{name:'Project memory'})).toContainText('Use one store.')
  await expect(page.getByRole('navigation',{name:'Outline'})).toHaveCount(0)
  // Escape closes one dialog at a time.
  await page.keyboard.press('Escape')
  await expect(page.getByRole('document',{name:'Project memory'})).toHaveCount(0)
  await expect(memory).toBeVisible()
})
