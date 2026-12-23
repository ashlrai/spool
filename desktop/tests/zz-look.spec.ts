import { test, visit } from './app'
import { demo } from './demo'
test('look',async({page})=>{
  await page.setViewportSize({width:390,height:844})
  await demo(page)
  await visit(page,'Usage')
  for(const theme of ['light','dark']){
    await page.evaluate(theme=>{document.documentElement.dataset.theme=theme},theme)
    await page.locator('.shares').scrollIntoViewIfNeeded()
    await page.locator('.shares').evaluate(e=>e.scrollIntoView({block:'start'}))
    await page.screenshot({path:process.env.PICS+'/shares 390 '+theme+'.png'})
  }
})
