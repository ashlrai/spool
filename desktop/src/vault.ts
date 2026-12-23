import { brandKey } from './brands/catalog'
import type { VaultAccount, VaultKey } from './types'

// Where the keys of some services may go. The engine has the same table. With
// this one the form is complete before anybody types a key into it.
export const known:Record<string,string>={
  ANTHROPIC_API_KEY:'api.anthropic.com', CLOUDFLARE_API_TOKEN:'api.cloudflare.com', DEEPSEEK_API_KEY:'api.deepseek.com',
  GEMINI_API_KEY:'generativelanguage.googleapis.com', GH_TOKEN:'api.github.com', GITHUB_TOKEN:'api.github.com',
  GROQ_API_KEY:'api.groq.com', HF_TOKEN:'huggingface.co', LINEAR_API_KEY:'api.linear.app', META_API_KEY:'api.meta.ai', MISTRAL_API_KEY:'api.mistral.ai',
  NOTION_API_KEY:'api.notion.com', OPENAI_API_KEY:'api.openai.com', OPENROUTER_API_KEY:'openrouter.ai', RESEND_API_KEY:'api.resend.com',
  SENTRY_AUTH_TOKEN:'sentry.io', SLACK_BOT_TOKEN:'slack.com', STRIPE_SECRET_KEY:'api.stripe.com', SUPABASE_ACCESS_TOKEN:'api.supabase.com',
  VERCEL_TOKEN:'api.vercel.com', XAI_API_KEY:'api.x.ai', ZAI_CODING_PLAN_KEY:'api.z.ai',
}
/** The service behind each tool that can be signed in to an account. */
const services:Record<string,string>={aws:'AWS',az:'Azure',docker:'Docker',gcloud:'Google Cloud',gh:'GitHub',kubectl:'Kubernetes',npm:'npm'}
export const servicesOf=(a:VaultAccount)=>a.signed_in.map(tool=>services[tool]??tool)

const brandOf=(host:string)=>brandKey(host.split(':')[0].split('.').slice(-2).join('-'))
/** The mark of a key's service: by where it may go, else by what it is called. */
export function markOf(item:VaultKey|VaultAccount){
  // An owner without a host can be on GitHub or GitLab. A sign-in tells.
  if('account' in item)return brandKey(servicesOf(item)[0]??'')??brandOf(item.owners.find(o=>o.includes('/'))?.split('/')[0]??'')
  const name=item.name.slice(item.name.indexOf('/')+1)
  return brandOf(item.hosts[0]??known[name]??'')??brandKey(name)
}
/** What a search finds it by. */
export const wordsOf=(item:VaultKey|VaultAccount)=>
  ('account' in item?['account',item.account,item.email??'',...item.owners,...servicesOf(item)]:['key',item.name,...item.hosts]).map(w=>w.toLowerCase())
