// Trusted synthetic staging scope only. No scope can be inferred from webhook metadata.
import {check,id} from './terms.mjs'
export const testAccount=value=>id(value)&&value.startsWith('acct_fixture_')
export const opaqueRef=value=>typeof value==='string'&&/^intent_[0-9a-f]{48}$/.test(value)
export const opaqueScope=scope=>scope?.referenceMode==='opaque-test-v1'&&scope.testOnly===true&&
  testAccount(scope.accountId)&&id(scope.owner)&&id(scope.customer)
export function expectedReference(scope,row,binding,event){
  check(opaqueScope(scope)&&row.mode==='managed'&&
    binding?.account===scope.accountId&&binding.owner===scope.owner&&binding.customer===scope.customer&&
    binding.owner===row.owner&&binding.customer===row.customer&&binding.session===row.session&&
    binding.request===row.request&&binding.digest===row.digest&&opaqueRef(binding.reference),
    'missing scoped intent binding')
  check(event.livemode===false&&(event.account===undefined||event.account===scope.accountId)&&
    event.data?.object?.customer===row.customer,'outside fixture account')
  // Account may be absent from direct-account Stripe Events. The dedicated
  // ingress signing secret and fixed test scope are a required separate fact.
  if(event.type.startsWith('checkout.session.'))
    check(event.data.object.id===binding.session&&event.data.object.client_reference_id===binding.reference,
      'checkout reference mismatch')
  return binding.reference
}
