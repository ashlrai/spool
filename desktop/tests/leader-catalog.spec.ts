import type { Page } from '@playwright/test'
import type { Account, Snapshot } from '../src/types'
import { expect, test } from './app'
import { demo, offered } from './demo'

const personal={...offered.accounts!.find(a=>a.id==='grok')!,name:'Personal'}
const team={...personal,id:'team',name:'Team',workers:['team'],groups:['team'],
  limits:personal.limits.map(l=>({...l,id:'team-week'})),
  models:personal.models!.map(m=>({...m,ways:m.ways.map(w=>({...w,worker:'team'}))}))}
const both:Snapshot={...offered,accounts:[personal,team],
  workers:{...offered.workers,team:{...offered.workers.grok,group:'team',windows:['team-week']}},
  groups:{...offered.groups,team:{...offered.groups.xai,windows:['team-week']}},
  windows:{...offered.windows,'team-week':offered.windows['grok-week']},
  actions:{...offered.actions,team:{writer:'team',readers:[]}}}
const who=(page:Page)=>page.getByRole('button',{name:/^Who answers:/})
const list=(page:Page)=>page.getByRole('dialog',{name:'Who answers'})

/** Opening the list asks the tools again. Hold that answer until the person is about to choose. */
async function opening(page:Page,snapshot:Snapshot){
  let give!:(s:Snapshot)=>void,first=true
  const next=new Promise<Snapshot>(resolve=>give=resolve)
  await demo(page,{get snapshot(){if(!first)return next;first=false;return snapshot}})
  await who(page).click()
  return (accounts:Account[])=>give({...snapshot,as_of:snapshot.as_of+1,accounts})
}

/** A changed list never takes the next Enter for consent to another choice. */
async function chooseAgain(page:Page){
  const menu=list(page),find=menu.getByRole('combobox')
  await find.press('Enter')
  await expect(find).toBeFocused()
  await expect(menu.getByRole('option',{selected:true})).toHaveCount(0)
  expect(await find.getAttribute('aria-activedescendant')).toBeNull()
  await expect(menu.getByRole('status')).toContainText('Choose again')
}

test('a search keeps the same account if it moves down the list',async({page})=>{
  const refresh=await opening(page,both),menu=list(page),find=menu.getByRole('combobox')
  await find.fill('Grok 4.7')
  refresh([team,personal])
  await expect(menu.getByRole('group').first()).toHaveAccessibleName(/^Team,/)
  await expect(menu.getByRole('group',{name:/^Personal,/}).getByRole('option',{selected:true})).toBeVisible()
})

for(const down of [false,true])
test('a refresh cannot switch accounts after '+(down?'an arrow key':'a search'),async({page})=>{
  const refresh=await opening(page,both),menu=list(page),find=menu.getByRole('combobox')
  await find.fill('Grok 4.7')
  if(down)await find.press('ArrowDown')
  const [gone,left]=down?[team,personal]:[personal,team]
  await expect(menu.getByRole('group',{name:new RegExp('^'+gone.name+',')}).getByRole('option',{selected:true})).toBeVisible()
  refresh([left,{...gone,models:gone.models!.slice(1)}])
  await expect(menu.getByRole('option')).toHaveCount(1)
  await chooseAgain(page)
  await find.press('ArrowDown')
  await find.press('Enter')
  await expect(who(page)).toHaveAccessibleName('Who answers: Grok 4.7')
})

test('a refresh cannot replace an effort with the usual one',async({page})=>{
  const refresh=await opening(page,offered),menu=list(page),find=menu.getByRole('combobox')
  await find.fill('6.3')
  await find.press('ArrowRight')
  await expect(menu.getByRole('option',{selected:true})).toHaveAccessibleName('GPT-6.3-Astra, high')
  const codex=offered.accounts!.find(a=>a.id==='codex')!
  refresh([{...codex,models:codex.models!.map(m=>({...m,ways:m.ways.filter(w=>w.effort!=='high')}))}])
  await expect(menu.getByRole('button',{name:'high',exact:true})).toHaveCount(0)
  await chooseAgain(page)
})

test('a model with no explicit effort can change its default',async({page})=>{
  const account=(effort:string)=>({...personal,models:[{name:'Grok 4.7',ways:[{worker:'grok',effort}]}]})
  const refresh=await opening(page,{...both,accounts:[account('high')]}),menu=list(page)
  await menu.getByRole('combobox').fill('Grok 4.7')
  await expect(menu.getByRole('option',{selected:true})).toHaveAccessibleName('Grok 4.7, high')
  refresh([account('low')])
  await expect(menu.getByRole('option')).toHaveAccessibleName('Grok 4.7, low')
  await chooseAgain(page)
})

test('Enter on a limit cannot choose a model when the limit resets',async({page})=>{
  const used={...personal,models:personal.models!.map((m,i)=>({...m,window:i?'second':'first'})),limits:[
    {...personal.limits[0],id:'first'},{...personal.limits[0],id:'second',state:'used_up' as const,percent_left:0}]}
  const refresh=await opening(page,{...both,accounts:[used]}),menu=list(page),find=menu.getByRole('combobox')
  await find.fill('Grok')
  await find.press('ArrowDown')
  await expect(menu.getByRole('option',{selected:true})).toHaveAccessibleName(/^Grok 4.6, used up/)
  refresh([personal])
  await expect(menu.getByRole('option',{name:'Grok 4.6',exact:true})).toBeVisible()
  await chooseAgain(page)
})

test('the same model on two recent accounts has two keyboard choices',async({page})=>{
  await demo(page,{snapshot:both})
  const menu=list(page),row=(name:string)=>menu.getByRole('group',{name:new RegExp('^'+name+',')}).getByRole('option').first()
  for(const name of ['Team','Personal']){await who(page).click();await row(name).click()}
  await who(page).click()
  const recent=menu.getByRole('group',{name:'Last used'}).getByRole('option')
  await expect(recent).toHaveCount(2)
  await page.keyboard.press('ArrowDown')
  await expect(recent.nth(1)).toHaveAttribute('aria-selected','true')
  await expect(recent.nth(0)).toHaveAccessibleName(/Personal/)
  await expect(recent.nth(1)).toHaveAccessibleName(/Team/)
  await page.keyboard.press('Enter')
  await who(page).click()
  await expect(row('Team')).toHaveAccessibleName('Grok 4.7, chosen')
})
