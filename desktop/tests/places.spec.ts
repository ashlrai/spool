import { expect, type Page } from '@playwright/test'
import { visit } from './app'
import { demo } from './demo'
import { createFleet, test } from './native'

const rail=(page:Page)=>page.getByRole('navigation',{name:'Factory'})
const places=(page:Page)=>rail(page).locator('.navList .railLink').evaluateAll(all=>all.map(x=>x.getAttribute('aria-label')))
const tabs=(page:Page)=>page.locator('.tabs button').allTextContents()
const go=(page:Page,name:string)=>rail(page).getByRole('button',{name,exact:true}).click()
const saved=(page:Page,layout:object)=>page.addInitScript(value=>{
  if(!sessionStorage.getItem('seeded')){sessionStorage.setItem('seeded','1');localStorage.setItem('spool.layout',value)}
},JSON.stringify(layout))
const every=['overview','live','queue','agents','usage','changes','improve','analytics','compute','models','integrations','updates','community']

test('five places hold every page, and each old number key still leads to its page',async({page,native})=>{
  createFleet(native.root)
  await native.trust(true)
  await native.load(page)
  await expect.poll(()=>places(page)).toEqual(['Home','Live','Work','Resources','Insights'])
  for(const [place,names] of [['Work',['Queue','Changes']],['Resources',['Everything','Usage','Compute','Connections']],['Insights',['Analytics','Spend','Improve']]] as const){
    await go(page,place)
    await expect.poll(()=>tabs(page)).toEqual(names)
    await expect(page.locator('.tabs [aria-current=page]')).toHaveText(names[0])
  }
  for(const [key,place,name] of [['1','Home','All at rest'],['2','Live','Live'],['3','Work','Queue'],['4','Resources','Everything'],['5','Resources','Usage'],['6','Work','Changes'],
    ['7','Insights','Analytics'],['8','Resources','Compute'],['9','Resources','Connections']]){
    await page.keyboard.press('ControlOrMeta+'+key)
    await expect(page.getByRole('heading',{level:1,name,exact:true})).toBeAttached()
    await expect(rail(page).locator('.navList [aria-current=page]')).toHaveAccessibleName(place)
  }
  // Old names still find their page, and pages without a tab show theirs while open.
  for(const [word,name] of [['work queue','Queue'],['topology','All at rest'],['integrations','Connections'],['memory','Shared memory'],['updates','This is a build of your own'],['challenges','Contribute']]){
    await visit(page,word)
    await expect(page.getByRole('heading',{level:1,name,exact:true})).toBeAttached()
  }
  await visit(page,'Routes')
  await expect.poll(()=>tabs(page)).toEqual(['Everything','Usage','Compute','Connections','Routes','Shared memory','Network'])
  await page.getByRole('button',{name:'Usage',exact:true}).click()
  await expect.poll(()=>tabs(page)).toEqual(['Everything','Usage','Compute','Connections'])
})

test('a screen reader hears which result of the search the arrow keys are on',async({page,native})=>{
  createFleet(native.root)
  await native.trust(true)
  await native.load(page)
  await page.getByRole('button',{name:'Search and commands'}).click()
  const box=page.getByRole('combobox',{name:'Search views, agents and jobs'}), chosen=page.getByRole('option',{selected:true})
  await box.fill('resources')
  await expect(chosen).toHaveText(/^Everything/)
  await page.keyboard.press('ArrowDown')
  await expect(chosen).toHaveText(/^Usage/)
  await expect(box).toHaveAttribute('aria-activedescendant',(await chosen.getAttribute('id'))!)
  // The results are one step for the Tab key, not sixty.
  await expect(page.locator('#commands [tabindex="0"]')).toHaveCount(0)
})

test('an arrangement saved by the older version moves to the places and their tabs',async({page,native})=>{
  createFleet(native.root)
  await native.trust(true)
  await saved(page,{accent:'walnut',prompts:['What is stuck?'],overview:{order:['work','map','allowances'],hidden:['map']},
    nav:{order:['overview','analytics','usage','agents','live','changes','queue','improve','compute','models','integrations','updates','community'],
      hidden:['live','compute','analytics','improve','community']}})
  await native.load(page)
  // Live and both pages that Insights had then were hidden, so those places are.
  await expect.poll(()=>places(page)).toEqual(['Home','Resources','Work'])
  await expect(page.locator('html')).toHaveAttribute('data-accent','walnut')
  await expect(page.locator('main .view h2').first()).toHaveText('Recent work')
  await go(page,'Resources')
  await expect.poll(()=>tabs(page)).toEqual(['Usage','Everything','Connections'])
  await go(page,'Work')
  await expect.poll(()=>tabs(page)).toEqual(['Changes','Queue'])
  // A hidden page still opens from the search and shows where it lives.
  await visit(page,'Analytics')
  await expect.poll(()=>places(page)).toEqual(['Home','Insights','Resources','Work'])
  await page.reload()
  await expect.poll(()=>places(page)).toEqual(['Home','Resources','Work'])
  await go(page,'Resources')
  await expect.poll(()=>tabs(page)).toEqual(['Usage','Everything','Connections'])
})

for(const [version,order] of [['0.1.5',every.filter(p=>p!=='improve')],['the last build',every]] as const)
  test(`the untouched arrangement of ${version} becomes the new one`,async({page,native})=>{
    createFleet(native.root)
    await native.trust(true)
    await saved(page,{nav:{order,hidden:[]}})
    await native.load(page)
    await expect.poll(()=>places(page)).toEqual(['Home','Live','Work','Resources','Insights'])
    await go(page,'Insights')
    await expect.poll(()=>tabs(page)).toEqual(['Analytics','Spend','Improve'])
    await go(page,'Resources')
    await expect.poll(()=>tabs(page)).toEqual(['Everything','Usage','Compute','Connections'])
  })

test('on a Mac the keys for commands are held with Command, and Control stays with the text',async({page})=>{
  await page.addInitScript(()=>Object.defineProperty(navigator,'platform',{value:'MacIntel'}))
  await demo(page)
  const message=page.getByLabel('Message the leader'),press=(key:string,held:object)=>message.dispatchEvent('keydown',{key,bubbles:true,cancelable:true,...held})
  await message.fill('What should')
  for(const key of ['n','b','k','j'])await press(key,{ctrlKey:true})
  await press('b',{metaKey:true})
  await expect(page.locator('.shell.mini')).toHaveCount(1)
  await expect(page.getByRole('dialog')).toHaveCount(0)
  await press('k',{metaKey:true})
  await expect(page.getByRole('dialog',{name:'Search and commands'})).toBeVisible()
})
