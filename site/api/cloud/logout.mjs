/** A computer signs itself out. Its token counts no more then. */
import {json, route, tokenHash} from './device.mjs'
import {cloudStore} from './state.mjs'

export const POST = request => route('POST', async ({store}) => {
  await store.dropInstallation(tokenHash(request))
  return json({signed_out: true})
})(request)
