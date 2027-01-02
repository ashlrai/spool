import { connectable, pretty } from './model'
import type { Entry, StarterProvider, Worker } from './types'

// How products are written. An unknown name is shown as it came.
const names = new Map(Object.entries({
  'codex-apps':'Codex Apps', github:'GitHub', gitlab:'GitLab', gmail:'Gmail', 'google-drive':'Google Drive',
  'google-calendar':'Google Calendar', 'google-contacts':'Google Contacts', 'google-docs':'Google Docs',
  'google-maps':'Google Maps', 'google-sheets':'Google Sheets', 'google-slides':'Google Slides',
  'google-workspace':'Google Workspace', 'microsoft-teams':'Microsoft Teams', posthog:'PostHog',
  'cloudflare-docs':'Cloudflare Docs', 'openai-docs':'OpenAI Docs', 'chrome-devtools':'Chrome DevTools',
  'claude-agent':'Claude Agent', 'openai-agents':'OpenAI Agents', 'vercel-ai':'Vercel AI',
  mcp:'MCP', xai:'xAI', 'gemini-cli':'Gemini CLI', lms:'LM Studio CLI', 'lm-studio':'LM Studio',
  duet:'Claude Duet', dot:'OpenAI Dot', 'claude-desktop':'Claude', chatgpt:'ChatGPT', 'codex-app':'Codex',
  'devin-desktop':'Devin', 'claude':'Claude',
  'grok':'Grok', 'agy':'Antigravity', 'codex':'Codex', 'ollama':'Ollama', 'devin':'Devin',
  'openai':'OpenAI', 'anthropic':'Anthropic', 'glm':'GLM', 'aws':'AWS', 'huggingface':'Hugging Face',
  'typescript-lsp':'TypeScript LSP', 'coderabbit':'CodeRabbit', 'postgres':'PostgreSQL',
  openrouter:'OpenRouter', deepseek:'DeepSeek', groq:'Groq', imessage:'iMessage', nvidia:'NVIDIA',
  'phantom-secrets':'Phantom Secrets', 'phantom-review':'Phantom Review', 'linkedin':'LinkedIn',
  ...connectable,
  'ashlr-ao':'Ashlr AO', 'ashlr-stack':'Ashlr Stack', 'mongodb':'MongoDB', 'vscode':'VS Code',
}))
export const nameOf = (id:string) => names.get(id) ?? pretty(id)
export const hostName = (id?:string|null) => !id||id==='local' ? 'This computer' : id
/** The same name inside a sentence. */
export const hostIn = (name:string) => name==='This computer' ? 'this computer' : name

// Commands are reviewed literals. Never put a host, account, worker name
// or any other report field on the clipboard or into a shell command.
export type Service={id:StarterProvider|'grok'|'gemini'; label:string; mark:string; source?:string; login:string; remote?:string}
export const services:Service[]=[
  {id:'codex',label:'Codex',mark:'codex',source:'codex login status',login:'codex login',remote:'codex login --device-auth'},
  {id:'claude',label:'Claude Code',mark:'claude-code',source:'claude auth status',login:'claude auth login'},
  {id:'devin',label:'Devin',mark:'devin',source:'devin auth status',login:'devin auth login'},
  {id:'grok',label:'Grok Build',mark:'grok',source:'grok models',login:'grok login',remote:'grok login --device-auth'},
  {id:'agy',label:'Antigravity',mark:'antigravity',source:'agy login --status',login:'agy login',remote:'agy login --no-browser'},
  {id:'gemini',label:'Gemini CLI',mark:'gemini-cli',login:'gemini'},
]
/** What to run on a computer to sign a tool in there. */
export function loginOf(provider?:string|null,host?:string|null){
  const tool=services.find(x=>x.id===(provider==='claude-code'?'claude':provider))
  return tool&&(hostName(host)!=='This computer'&&tool.remote||tool.login)
}
/** The same for an agent. One with an account of its own is named, since the command of the tool
 * would sign in the first account again. That is only shown, so it never gets to the clipboard. */
export const ownLogin=({sign_in,peer}:Pick<Worker,'sign_in'|'peer'>)=>sign_in&&'spool access --sign-in '+sign_in+(peer?' --host '+peer:'')
/** Whether an entry of the inbox is about the sign-in of this tool there, or of an account of its own. */
export const isSignIn=(e:Entry,provider?:string|null,host?:string|null,own?:string|null)=>e.kind==='signin'&&e.provider===provider&&e.host===(host??'local')&&
  /^(-\d+)?$/.test(e.id.replace('signin-'+[provider,own,host??'local'].filter(Boolean).join('-'),''))
