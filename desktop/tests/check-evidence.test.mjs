// From desktop, run with Node 22+:
// node --experimental-strip-types --test tests/check-evidence.test.mjs
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { resolve } from 'node:path'
import CheckEvidence from './check-evidence.ts'

const safe={file:resolve('tests/pool.spec.ts'),line:100,column:2}
const elsewhere={file:resolve('outside','SYNTHETIC-private-秘密.ts'),line:12,column:1}
const step=(location,title,error={message:'SYNTHETIC-PRIVATE'})=>({category:'expect',location,title,error,steps:[]})
const probe=(location,steps,outcome='unexpected',error={location:elsewhere})=>({location,outcome:()=>outcome,results:[{steps,error}]})

async function report(tests){
  const reporter=new CheckEvidence()
  reporter.onBegin({}, {allTests:()=>tests})
  const lines=[],original=console.log
  try{console.log=line=>lines.push(line);await reporter.onExit()}
  finally{console.log=original}
  return lines
}

test('failed assertions are limited to six coordinates and known matcher names',async()=>{
  const lines=await report([
    probe(safe,[step({...safe,line:102},'Expect "toContainText with a synthetic value"')]),
    probe(safe,[step({...safe,line:104},'Expect "toBeGreaterThanOrEqual"')]),
    ...Array.from({length:6},()=>probe(safe,[step(safe,'Expect "toBe"')]))
  ])
  assert.equal(lines.length,7)
  assert.equal(lines[0],'UI failure: tests/pool.spec.ts:100:2; toContainText at tests/pool.spec.ts:102:2')
  assert.equal(lines[1],'UI failure: tests/pool.spec.ts:100:2; toBeGreaterThanOrEqual at tests/pool.spec.ts:104:2')
  assert.equal(lines.at(-1),'UI failures omitted: 2')
})

test('private paths, error values and arbitrary Unicode or ANSI titles are not copied',async()=>{
  const lines=await report([
    probe(elsewhere,[step(elsewhere,'\u001b[31m/private/SYNTHETIC-秘密')]),
    probe(safe,[step(safe,'Expect "toSomePrivateSecret"')]),
  ])
  assert.deepEqual(lines,[
    'UI failure: fixture location unavailable; expect; assertion location unavailable',
    'UI failure: tests/pool.spec.ts:100:2; expect at tests/pool.spec.ts:100:2'
  ])
})

test('recovered assertions, expected failures and flaky passes are not final failures',async()=>{
  const lines=await report([
    probe(safe,[{category:'expect',steps:[step(safe,'Expect "toContainText"')]},step({...safe,line:105},'Expect "toHaveText"')]),
    probe(safe,[step(safe,'Expect "toBe"')],'expected'),
    probe(safe,[step(safe,'Expect "toBe"')],'flaky'),
  ])
  assert.deepEqual(lines,['UI failure: tests/pool.spec.ts:100:2; toHaveText at tests/pool.spec.ts:105:2'])
})
