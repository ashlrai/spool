// What makers give on top, from the real list: the engine names it and the bridge opens its page.
import { mkdirSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { expect, visit } from './app'
import { createFleet, test } from './native'

test('Offers names what fits the accounts, says when a page has changed, and opens it by the name of the offer',async({page,native})=>{
  createFleet(native.root)
  const {token}=await native.trust(),name='API credits with a Claude plan'
  await native.load(page)
  const go=async()=>{await visit(page,'Usage');await page.getByRole('button',{name:'Offers',exact:true}).click()}
  await go()
  const plans=page.getByRole('region',{name:'You have a plan'}),offer=plans.getByRole('listitem').filter({hasText:name}),dialog=page.getByRole('dialog',{name})
  await expect(offer).toContainText('You give: No data')
  await expect(offer).not.toContainText('Page has changed')
  // Nobody here pays for calls.
  await expect(page.getByRole('region',{name:'You pay for an API'})).toHaveCount(0)
  await offer.click()
  await expect(dialog).toContainText('You claim it at Anthropic. Spool does not do that for you.')
  await dialog.getByRole('button',{name:'Open its page'}).click()
  // This build has no browser, so it says what it would have opened.
  await expect(dialog.getByRole('alert')).toContainText('Open https://platform.claude.com/')
  for(const name of ['https://evil.example','Tokens for shared traffic'])
    await expect(native.invoke({token,request:{op:'openOffer',name}})).rejects.toThrow('does not fit your accounts')

  const {page:address}=native.cli('offers').more.find((o:{name:string})=>o.name===name),at=Math.floor(Date.now()/1000)
  mkdirSync(join(native.root,'.spool'),{recursive:true})
  writeFileSync(join(native.root,'.spool','offer-pages.json'),JSON.stringify({[address]:{looked_at:at,read_at:at,gone:['$100']}}))
  await page.reload()
  await go()
  await expect(offer).toContainText('Page has changed')
  await offer.click()
  await expect(dialog).toContainText('The page no longer shows $100. Look there before you count on it.')
})
