import { expect, test, visit } from './app'
import { demo } from './demo'

test('the details of an agent say with which model it does which work',async({page})=>{
  await demo(page)
  await visit(page,'opus')
  const sheet=page.getByRole('dialog'), rows=sheet.locator('.formSection',{hasText:'Latest work'}).locator('.detail')
  // What it left and what others do is not there.
  await expect(rows).toHaveText(['Improve .rs filesOpus 5.6 high: 177 of 200 went well, about 36s eachTries Opus 5.6 extra high: 6 of 7 went well, about 58s each',
    'ReviewOpus 5.6 high: 199 of 200 went well, about 11s each'])
})
