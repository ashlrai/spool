import { expect, test } from '@playwright/test'
import { join } from 'node:path'

declare function paint(scene:unknown):void

test('the phone companion keeps a long job ID and its result in view',async({page})=>{
  await page.setViewportSize({width:320,height:568})
  await page.route('**/*',route=>{
    const file=new URL(route.request().url()).pathname.slice(1)
    return /^companion\.(html|css|js|webmanifest)$/.test(file)
      ? route.fulfill({path:join('..','src','remote','page',file)}) : route.abort()
  })
  await page.goto('/companion.html')
  const name='x'.repeat(94) // Longest ID accepted by the queue.
  for(const [passed,state] of [[null,'codex, at work'],[true,'Passed'],[false,'Failed']] as const){
    const row=await page.evaluate(scene=>{
      paint(scene)
      const status=document.querySelector('#threads span')!
      const box=status.getBoundingClientRect()
      return {
        name:document.querySelector('#threads b')?.textContent,state:status.textContent,
        width:document.documentElement.scrollWidth,visible:box.width>0&&box.left>=0&&box.right<=innerWidth,
      }
    },{running:passed===null?1:0,threads:[{name,agent:'codex',passed}]})
    expect(row).toEqual({name,state,width:320,visible:true})
  }
})
