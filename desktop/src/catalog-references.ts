// References only: these are not executable worker registrations, installed apps,
// models offered by an account, authorization, or evidence of a connected route.
export type ReferenceSurface={id:string;name:string;mark:string;says:string;url:string;group:'desktop'|'server'}
export const referenceSurfaces:ReferenceSurface[]=[
  {
    "id": "ref-grok-build-desktop",
    "name": "Grok Build Agents Window",
    "mark": "grok",
    "says": "Desktop editor; installed separately from the Grok TUI. No native desktop route verified.",
    "url": "https://docs.grok.com/build/agents-window/help/getting-started/install",
    "group": "desktop"
  },
  {
    "id": "ref-antigravity-app",
    "name": "Google Antigravity App",
    "mark": "antigravity",
    "says": "Desktop and managed remote sessions. Spool's agy route is local; remote route not verified.",
    "url": "https://antigravity.google/docs/remote-agents/",
    "group": "desktop"
  },
  {
    "id": "ref-copilot-cloud",
    "name": "GitHub Copilot cloud agent",
    "mark": "github-copilot",
    "says": "Managed issue-to-PR session, distinct from Copilot CLI. Not a Spool hosted route.",
    "url": "https://docs.github.com/en/copilot/how-tos/use-copilot-agents/cloud-agent/use-cloud-agent-on-github",
    "group": "desktop"
  },
  {
    "id": "ref-openhands-cloud",
    "name": "OpenHands Cloud",
    "mark": "openhands",
    "says": "Hosted agent sandboxes. Separate from the local OpenHands CLI route.",
    "url": "https://docs.openhands.dev/overview/introduction",
    "group": "desktop"
  },
  {
    "id": "ref-zed-editor",
    "name": "Zed Agent Panel",
    "mark": "reference-editor",
    "says": "Editor and ACP client, not a standalone headless Spool agent.",
    "url": "https://zed.dev/docs/ai/agents",
    "group": "desktop"
  },
  {
    "id": "ref-vllm-server",
    "name": "vLLM",
    "mark": "vllm",
    "says": "OpenAI-compatible inference server. Exact local model and endpoint need a test.",
    "url": "https://docs.vllm.ai/en/latest/serving/online_serving/openai_compatible_server/",
    "group": "server"
  },
  {
    "id": "ref-llama-cpp-server",
    "name": "llama.cpp",
    "mark": "local",
    "says": "CPU/GPU local inference server. Exact model and response need a test.",
    "url": "https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md",
    "group": "server"
  },
  {
    "id": "ref-docker-model-runner",
    "name": "Docker Model Runner",
    "mark": "docker",
    "says": "Local model serving. Confirm its endpoint path before using the generic server route.",
    "url": "https://docs.docker.com/ai/model-runner/api-reference/",
    "group": "server"
  },
  {
    "id": "ref-mlx-lm-server",
    "name": "MLX LM",
    "mark": "local",
    "says": "Apple silicon inference; experimental server, for isolated testing only.",
    "url": "https://github.com/ml-explore/mlx-lm/blob/main/mlx_lm/SERVER_V2.md",
    "group": "server"
  },
  {
    "id": "ref-nvidia-nim",
    "name": "NVIDIA NIM",
    "mark": "local",
    "says": "GPU inference service. Exact endpoint, authorization and model need a test.",
    "url": "https://docs.nvidia.com/nim/large-language-models/reference/api-reference",
    "group": "server"
  }
]
