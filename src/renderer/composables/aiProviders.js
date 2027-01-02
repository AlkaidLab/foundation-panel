/**
 * AI provider presets for the Mita control-panel entry point.
 */

export const STORAGE_KEY = 'sunshine-ai-config'

export const DEFAULT_ABR_AI = Object.freeze({ enabled: false, cooldownSeconds: 60, hourlyLimit: 12 })

export const DEFAULT_CONFIG = {
  provider: 'openai',
  apiKey: '',
  apiKeyConfigured: false,
  apiBase: 'https://api.openai.com/v1',
  model: 'gpt-4.1-mini',
  compatibility: 'openai-chat',
  providerOptions: {},
  temperature: 0.3,
  max_tokens: 2048,
  enabled: false,
}

export const AI_PROVIDERS = [
  {
    label: 'OpenAI',
    value: 'openai',
    base: 'https://api.openai.com/v1',
    models: ['gpt-4.1-mini', 'gpt-4.1', 'gpt-4o-mini'],
    apiType: 'openai',
    compatibility: 'openai-chat',
  },
  {
    label: 'Azure OpenAI v1',
    value: 'azure',
    base: '',
    placeholder: 'https://YOUR-RESOURCE.openai.azure.com/openai/v1',
    models: [],
    apiType: 'openai',
    compatibility: 'openai-chat',
  },
  {
    label: 'OpenCode Go',
    value: 'opencode-go',
    base: 'https://opencode.ai/inference/go/v1',
    models: ['deepseek-v4.1-flash', 'deepseek-v4-pro', 'glm-5.3'],
    apiType: 'openai',
    compatibility: 'openai-chat',
  },
  {
    label: 'Anthropic',
    value: 'anthropic',
    base: 'https://api.anthropic.com',
    models: ['claude-3-5-haiku-latest', 'claude-sonnet-4-5'],
    apiType: 'anthropic',
    compatibility: 'anthropic-messages',
  },
  {
    label: 'DeepSeek',
    value: 'deepseek',
    base: 'https://api.deepseek.com/v1',
    models: ['deepseek-chat', 'deepseek-reasoner'],
    apiType: 'openai',
    compatibility: 'openai-chat',
  },
  {
    label: 'Qwen',
    value: 'qwen',
    base: 'https://dashscope.aliyuncs.com/compatible-mode/v1',
    models: ['qwen-plus', 'qwen-turbo', 'qwen-max'],
    apiType: 'openai',
    compatibility: 'openai-chat',
  },
  {
    label: 'Gemini',
    value: 'gemini',
    base: 'https://generativelanguage.googleapis.com/v1beta/openai',
    models: ['gemini-2.5-flash', 'gemini-2.5-pro'],
    apiType: 'openai',
    compatibility: 'openai-chat',
  },
  {
    label: 'OpenRouter',
    value: 'openrouter',
    base: 'https://openrouter.ai/api/v1',
    models: ['openai/gpt-4.1-mini', 'anthropic/claude-sonnet-4.5', 'deepseek/deepseek-chat-v3.1'],
    apiType: 'openai',
    compatibility: 'openai-chat',
  },
  {
    label: 'Ollama',
    value: 'ollama',
    base: 'http://localhost:11434/v1',
    models: ['llama3.1', 'qwen2.5', 'gemma3'],
    apiType: 'openai',
    compatibility: 'openai-chat',
  },
  {
    label: 'Mita / Custom',
    value: 'custom',
    base: '',
    models: [],
    apiType: 'openai',
    compatibility: 'openai-chat',
  },
]

// Empty choice means use the upstream default and omit the option entirely.
export function advancedChoices({ provider, compatibility }) {
  const messages = compatibility === 'anthropic-messages' || provider === 'anthropic'
  const fields = {}
  if (messages || ['custom', 'azure'].includes(provider)) fields.auth = ['bearer', 'api-key', 'x-api-key']
  if (messages) {
    fields.version = ['2023-06-01', '2026-10-21']
    return fields
  }
  if (['openai', 'azure', 'ollama', 'custom'].includes(provider)) fields.tokens = ['max_tokens', 'max_completion_tokens']
  if (['openai', 'azure', 'gemini', 'ollama', 'custom'].includes(provider)) {
    fields.effort = ['low', 'medium', 'high']
    if (['openai', 'azure'].includes(provider)) fields.effort.unshift('none')
  }
  if (['qwen', 'deepseek'].includes(provider)) fields.thinking = ['enabled', 'disabled']
  return fields
}

export function numericSettings(config) {
  const temperature = config.providerOptions?.omitTemperature ? DEFAULT_CONFIG.temperature : Number(config.temperature)
  const max_tokens = Number(config.max_tokens)
  if ((!config.providerOptions?.omitTemperature && (config.temperature == null || String(config.temperature).trim() === '')) || !Number.isFinite(temperature) ||
      temperature < 0 || temperature > (config.compatibility === 'anthropic-messages' ? 1 : 2) ||
      !Number.isInteger(max_tokens) || max_tokens < 1 || max_tokens > 1048576) return null
  return { temperature, max_tokens }
}
