import type { Access, Model } from './types'

export type BuiltinName = 'new' | 'compact' | 'model' | 'mode' | 'help'

export interface BuiltinCommand {
  name: BuiltinName
  description: string
  hint: string
}

// Built-in slash commands are handled in the composer; custom markdown files
// with the same names are ignored by the backend so they cannot shadow them.
export const BUILTIN_COMMANDS: BuiltinCommand[] = [
  { name: 'new', description: 'Начать новый чат', hint: '' },
  { name: 'compact', description: 'Сжать контекст этого чата', hint: '' },
  { name: 'model', description: 'Выбрать модель или открыть меню моделей', hint: '[модель]' },
  { name: 'mode', description: 'Режим доступа: ask, auto или full', hint: '[ask|auto|full]' },
  { name: 'help', description: 'Показать команды и упоминания файлов', hint: '' },
]

export const BUILTIN_NAMES = new Set<string>(BUILTIN_COMMANDS.map((command) => command.name))

export interface SlashInput {
  name: string
  args: string
}

// Parses a message that starts with `/`. Returns null for normal messages, so
// only text that begins with a slash is treated as a command.
export function parseSlash(text: string): SlashInput | null {
  const trimmed = text.trim()
  if (!trimmed.startsWith('/')) return null
  const match = /^\/(\S+)(?:\s+([\s\S]*))?$/.exec(trimmed)
  if (!match) return { name: '', args: '' }
  return { name: match[1].toLowerCase(), args: (match[2] ?? '').trim() }
}

export interface AccessMode {
  value: Access
  label: string
}

export const ACCESS_MODES: AccessMode[] = [
  { value: 'ask', label: 'Спрашивать разрешение' },
  { value: 'auto', label: 'Одобрять за меня' },
  { value: 'full', label: 'Полный доступ' },
]

export function parseAccess(arg: string): Access | undefined {
  const value = arg.trim().toLowerCase()
  if (value === 'ask' || value === 'спрашивать') return 'ask'
  if (value === 'auto' || value === 'одобрять' || value === 'авто') return 'auto'
  if (value === 'full' || value === 'полный') return 'full'
  return undefined
}

export function nextAccess(current: Access): Access {
  return current === 'ask' ? 'auto' : current === 'auto' ? 'full' : 'ask'
}

const normalize = (value: string) =>
  value
    .trim()
    .replace(/^["']|["']$/g, '')
    .toLowerCase()
    .replace(/\s+/g, ' ')

function modelAliases(model: Model): string[] {
  const id = normalize(model.id)
  const withoutPrefix = id.replace(/^gpt-/, '')
  return [
    id,
    normalize(model.name),
    normalize(id.replace(/^gpt-/, '').replace(/-/g, ' ')),
    normalize(id.replace(/-/g, ' ')),
    normalize(withoutPrefix),
  ]
}

// `/model <id|name>`: matches the catalog id or a human name, ignoring case
// and spacing so both `gpt-6.2-sol` and `GPT 6.2 Sol` work.
export function findModel(models: Model[], query: string): Model | undefined {
  const wanted = normalize(query)
  if (!wanted) return undefined
  const aliases = modelAliases
  return models.find((model) => aliases(model).includes(wanted))
}

export interface MentionQuery {
  start: number
  query: string
  quoted: boolean
}

// Finds the `@` token before the caret. A mention only starts at the beginning
// of the message or after whitespace, so e-mail addresses are not triggers.
export function mentionAt(text: string, caret: number): MentionQuery | null {
  const before = text.slice(0, caret)
  const quoted = /(?:^|\s)@"([^"\n]*)$/.exec(before)
  if (quoted) {
    return {
      start: before.length - quoted[1].length - 2,
      query: quoted[1],
      quoted: true,
    }
  }
  const plain = /(?:^|\s)@([^\s@"\n]*)$/.exec(before)
  if (plain) {
    return {
      start: before.length - plain[1].length - 1,
      query: plain[1],
      quoted: false,
    }
  }
  return null
}

export function mentionToken(path: string): string {
  return /\s/.test(path) ? `@"${path}"` : `@${path}`
}

// Filters workspace files for `@` autocomplete: prefix matches on the whole
// path first, then folder starts, then file-name matches, then substrings.
export function filterFiles(files: string[], query: string, limit = 40): string[] {
  const wanted = query.toLowerCase()
  if (!wanted) return files.slice(0, limit)
  const base = wanted.split('/').pop() ?? wanted
  const scored: { path: string; score: number }[] = []
  for (const path of files) {
    const lower = path.toLowerCase()
    const name = lower.split('/').pop() ?? lower
    let score = -1
    if (lower.startsWith(wanted)) score = 0
    else if (lower.includes('/' + wanted)) score = 1
    else if (base && name.startsWith(base)) score = 2
    else if (lower.includes(wanted)) score = 3
    if (score >= 0) scored.push({ path, score })
  }
  scored.sort(
    (a, b) =>
      a.score - b.score ||
      a.path.length - b.path.length ||
      a.path.localeCompare(b.path, 'en'),
  )
  return scored.slice(0, limit).map((item) => item.path)
}

// Finds a slash command name being typed at the very start of the message.
// Arguments after whitespace are handled by `commandArgsAt` instead.
export function commandAt(text: string, caret: number): { query: string } | null {
  const before = text.slice(0, caret)
  const match = /^\/([^\s\n]*)$/.exec(before)
  if (!match) return null
  return { query: match[1].toLowerCase() }
}

// Argument suggestions for commands that have a fixed list: `/model` and
// `/mode`. Custom commands accept free-form text and show no menu.
export function commandArgsAt(
  text: string,
  caret: number,
): { name: 'model' | 'mode'; query: string } | null {
  const before = text.slice(0, caret)
  const match = /^\/([a-zA-Z0-9_-]+)\s+([^\n]*)$/.exec(before)
  if (!match) return null
  const name = match[1].toLowerCase()
  if (name !== 'model' && name !== 'mode') return null
  return { name, query: match[2] }
}
