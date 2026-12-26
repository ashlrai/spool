import { expect, test, visit } from './app'
import { demo } from './demo'

test('phone access distinguishes configured leader preference from an answer',async({page})=>{
  await demo(page,{phone:{running:true,policy:{start:true,leaders:['codex','opus']},devices:[],address:null,error:null,pairing_expires_at:null}})
  await visit(page,'Phone access')
  const row=page.getByRole('dialog',{name:'Phone access'}).locator('.checkRow').filter({hasText:'Message the leader'})
  await expect(row).toContainText('First preference: GPT-6.3-Astra medium, with 1 more allowed.')
  await expect(row).toContainText('Who answered is shown in the conversation.')
  await expect(row).not.toContainText('Answered by')
  await expect(row).not.toContainText('Each message uses one call')
  await expect(row.getByRole('checkbox')).toBeChecked()
})

test('a single allowed leader does not claim a completed answer',async({page})=>{
  await demo(page,{phone:{running:true,policy:{start:true,leaders:['opus']},devices:[],address:null,error:null,pairing_expires_at:null}})
  await visit(page,'Phone access')
  const row=page.getByRole('dialog',{name:'Phone access'}).locator('.checkRow').filter({hasText:'Message the leader'})
  await expect(row).toContainText('First preference: Opus 5.6 high.')
  await expect(row).not.toContainText('more allowed')
  await expect(row).not.toContainText('Answered by')
})
