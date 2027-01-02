import agents from '../../../adapters/agents.json' with { type: 'json' }

// Asset filenames come exclusively from this catalog, never from a pool or model string.
export const brandTones = {
  spool: 'color',
  freefall: 'color',
  openai: 'mono',
  codex: 'color',
  'chatgpt-dot': 'mono',
  claude: 'color',
  'claude-code': 'color',
  'claude-duet': 'color',
  anthropic: 'mono',
  gemini: 'color',
  'gemini-cli': 'color',
  antigravity: 'color',
  grok: 'mono',
  grokbot: 'mono',
  xai: 'mono',
  devin: 'mono',
  'devin-bot': 'color',
  zai: 'mono',
  ollama: 'mono',
  lmstudio: 'mono',
  chrome: 'color',
  cursor: 'mono',
  github: 'mono',
  'github-copilot': 'mono',
  mcp: 'mono',
  qwen: 'mono',
  deepseek: 'color',
  opencode: 'mono',
  windsurf: 'mono',
  openrouter: 'mono',
  litellm: 'mono',
  cline: 'mono',
  kilocode: 'mono',
  kiro: 'color',
  huggingface: 'color',
  vllm: 'color',
  mistral: 'color',
  perplexity: 'color',
  meta: 'color',
  minimax: 'color',
  kimi: 'mono',
  azure: 'color',
  googlecloud: 'color',
  gemma: 'mono',
  airtable: 'color',
  asana: 'color',
  atlassian: 'color',
  aws: 'mono',
  cloudflare: 'color',
  coderabbit: 'color',
  confluence: 'color',
  docker: 'color',
  dropbox: 'color',
  exa: 'color',
  figma: 'color',
  firecrawl: 'color',
  git: 'color',
  gitlab: 'color',
  gmail: 'color',
  'google-calendar': 'color',
  'google-drive': 'color',
  'google-maps': 'color',
  'google-services': 'color',
  higgsfield: 'color',
  jira: 'color',
  linear: 'mono',
  linkedin: 'color',
  microsoft: 'color',
  miro: 'color',
  mongodb: 'color',
  neon: 'color',
  netlify: 'color',
  nodejs: 'color',
  notion: 'mono',
  playwright: 'color',
  postgres: 'color',
  posthog: 'color',
  prisma: 'mono',
  python: 'color',
  redis: 'color',
  rust: 'mono',
  sentry: 'mono',
  shopify: 'color',
  slack: 'color',
  snowflake: 'color',
  supabase: 'color',
  tavily: 'color',
  terraform: 'color',
  todoist: 'color',
  trello: 'color',
  twilio: 'color',
  typescript: 'color',
  vercel: 'mono',
  zapier: 'color',
  zoom: 'color',
  '1password': 'color',
  algolia: 'color',
  apple: 'mono',
  auth0: 'color',
  clerk: 'color',
  datadog: 'color',
  discord: 'color',
  elevenlabs: 'mono',
  firebase: 'color',
  flyio: 'color',
  framer: 'color',
  grafana: 'color',
  hubspot: 'color',
  intercom: 'color',
  linux: 'color',
  npm: 'color',
  pagerduty: 'color',
  planetscale: 'mono',
  railway: 'mono',
  raycast: 'color',
  render: 'mono',
  replicate: 'mono',
  resend: 'mono',
  salesforce: 'color',
  sendgrid: 'color',
  stripe: 'color',
  tailscale: 'mono',
  telegram: 'color',
  turso: 'color',
  upstash: 'color',
  webflow: 'color',
  whatsapp: 'color',
  windows: 'color',
  aider: 'mono',
  'ibm-bob': 'mono',
  codebuddy: 'mono',
  conductor: 'mono',
  crush: 'color',
  emdash: 'mono',
  openclaw: 'color',
  paradev: 'mono',
  poolside: 'mono',
  qoder: 'mono',
  stakpak: 'mono',
  t3code: 'mono',
  amp: 'color',
  auggie: 'mono',
  continue: 'mono',
  droid: 'mono',
  goose: 'mono',
  hermes: 'mono',
  instinct: 'mono',
  junie: 'color',
  muse: 'color',
  openhands: 'mono',
  pi: 'mono',
  warp: 'mono',
  autohand: 'color',
  'autohand-dark': 'color',
  'command-code': 'color',
  'oh-my-pi': 'color',
  openclaude: 'color',
  reasonix: 'color',
  'rovo-dev': 'color',
  'guide-hosted': 'mono',
} as const

type Key = keyof typeof brandTones

const aliases: Record<string, Key> = {
  'open-ai': 'openai', chatgpt: 'openai', 'chat-gpt': 'openai', gpt: 'openai',
  skydive: 'openai', 'chat-gpt-codex': 'codex',
  'openai-codex': 'codex', 'open-ai-codex': 'codex', 'chatgpt-codex': 'codex',
  'claude-console': 'anthropic', 'anthropic-claude': 'claude', 'anthropic-claude-code': 'claude-code',
  'claude-cli': 'claude-code', claudecode: 'claude-code',
  duet: 'claude-duet', claudeduet: 'claude-duet', 'anthropic-duet': 'claude-duet',
  'open-ai-dot': 'chatgpt-dot', 'openai-dot': 'chatgpt-dot',
  fable: 'claude', opus: 'claude', sonnet: 'claude', haiku: 'claude',
  agy: 'antigravity', 'google-antigravity': 'antigravity',
  'google-ai-ultra-antigravity': 'antigravity', 'google-ultra-antigravity': 'antigravity',
  'google-gemini': 'gemini', 'google-gemini-cli': 'gemini-cli',
  'google-ai': 'gemini', 'google-ultra': 'gemini', 'google-short': 'gemini',
  'google-week': 'gemini', 'google-weekly': 'gemini',
  'google-cloud': 'googlecloud', 'google-chrome': 'chrome',
  'grok-bot': 'grokbot', 'x-ai': 'xai', 'xai-grok': 'grok', 'x-ai-grok': 'grok',
  grokbuild: 'grok', 'xai-grokbuild': 'grok', 'x-ai-grokbuild': 'grok',
  'xai-grok-bot': 'grokbot', 'xai-grokbot': 'grokbot',
  'x-ai-grok-bot': 'grokbot', 'x-ai-grokbot': 'grokbot',
  'cognition-devin': 'devin', 'cognition-ai-devin': 'devin', devincli: 'devin',
  glm: 'zai', 'z-ai': 'zai', zhipu: 'zai', chatglm: 'zai',
  'lm-studio': 'lmstudio', 'open-code': 'opencode', 'open-router': 'openrouter',
  'kilo-code': 'kilocode', 'hugging-face': 'huggingface', 'deep-seek': 'deepseek',
  copilot: 'github-copilot', githubcopilot: 'github-copilot',
  'model-context-protocol': 'mcp', llama: 'meta', 'meta-llama': 'meta',
  codestral: 'mistral', devstral: 'mistral', mixtral: 'mistral',
  moonshot: 'kimi',
  googlecalendar: 'google-calendar', gcal: 'google-calendar',
  googledrive: 'google-drive', gdrive: 'google-drive',
  googlemail: 'gmail', 'google-mail': 'gmail',
  'google-workspace': 'google-services', 'google-contacts': 'google-services',
  'google-docs': 'google-services', 'google-sheets': 'google-services',
  'google-slides': 'google-services', 'post-hog': 'posthog',
  outlook: 'microsoft', teams: 'microsoft', sharepoint: 'microsoft',
  'node-js': 'nodejs', node: 'nodejs', 'type-script': 'typescript',
  postgresql: 'postgres', 'mongo-db': 'mongodb', 'cloud-flare': 'cloudflare',
  'one-password': '1password', 'fly-io': 'flyio', fly: 'flyio', 'send-grid': 'sendgrid',
}

/** The mark of the tool a worker drives, and of the model inside it. */
export function workerMarks(id: string, provider?: string | null, model?: string | null) {
  const key = identityMark(provider, id) ?? brandKey(id)
  const tool = key === 'claude' && provider ? 'claude-code' : key
  const maker = brandKey(model ?? '')
  return { tool, maker: maker === tool ? null : maker }
}

// Match whole names before prefixes, so Claude Code and GitHub Copilot keep
// their own marks. The extra suffixes cover profiles, quotas and model IDs.
const names = new Map<string, Key>(Object.entries(aliases))
for (const agent of agents) if (agent.mark in brandTones && !names.has(agent.id)) names.set(agent.id, agent.mark as Key)
for (const key of Object.keys(brandTones) as Key[]) names.set(key, key)

// Display only. An agent's name is never evidence about its provider. When
// the provider is generic, accept only a registered, complete worker key.
export function identityMark(provider?: string | null, worker?: string | null) {
  const known = brandKey(provider ?? '')
  if (known) return known
  if (worker === 'local' || worker === 'search') return worker
  return names.get(worker?.toLowerCase() ?? '') ?? null
}

export function brandKey(id: string): Key | null {
  if (typeof id !== 'string' || id.length > 256 || /\.\.|:\/\/|^\s*[\\/]|[<>"\\]/.test(id)) return null
  const label = id.trim().toLowerCase().replace(/[\s_.:/·-]+/g, '-')
  // The Google group in a Spool starter kit meters the Gemini Models bucket.
  if (label === 'google') return 'gemini'
  // Match these product names exactly. Generic dot-prefixed services do
  // not establish a relationship with ChatGPT.
  if (label === 'dot' || label === 'dots') return 'chatgpt-dot'
  if (/^mini-max(?:-|$)/.test(label)) return 'minimax'
  const value = label.replace(/^(?:mini|studio|here|peer-\d+|mlx-community)-/, '')
  if (/^swe-[0-9]/.test(value)) return 'devin'
  if (/^qwen\d/.test(value) || value.endsWith('-qwen')) return 'qwen'
  if (/^llama\d/.test(value)) return 'meta'
  if (/^gemma\d/.test(value)) return 'gemma'
  if (/^o[1-9]\d*(?:-|$)/.test(value)) return 'openai'
  if (/^(?:neon|carbon|hydrogen)-(?:low|medium|high|xhigh)$/.test(value)) return 'gemini'
  if (/^openai-compatible(?:-|$)/.test(value)) return null
  let prefix = value
  while (prefix) {
    const match = names.get(prefix)
    if (match) return match
    const end = prefix.lastIndexOf('-')
    if (end <= 0) break
    prefix = prefix.slice(0, end)
  }
  return null
}
