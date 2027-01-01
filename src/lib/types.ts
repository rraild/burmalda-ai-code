export interface LimitWindow {
  usedPercent: number
  windowMinutes: number | null
  resetsAt: number | null
}
export interface AccountLimits {
  session: LimitWindow | null
  weekly: LimitWindow | null
  plan: string | null
  credits: string | null
  updatedAt: number
}
export interface Account {
  id: string
  email: string
  plan: string
  enabled: boolean
  priority: number
  status: 'ok' | 'limited' | 'needs_relogin'
  limitedUntil: number | null
  lastError: string | null
  limits?: AccountLimits | null
}
export interface Workspace {
  id: string
  name: string
  path: string
  isDefault: boolean
}
export const DEFAULT_WORKSPACE_LABEL = 'Burmalda AI Code · папка по умолчанию'
export interface Model {
  id: string
  name: string
  levels: string[]
  supportsImages?: boolean
  contextWindow?: number
}
export interface ContextState {
  tokens: number
  limit: number
  compacting?: boolean
  compacted?: boolean
  error?: string
}
export type Access = 'ask' | 'auto' | 'full'
export interface Session {
  access: Access
  effort: string
  id: string
  title: string
  model: string
  workspaceId: string
  updatedAt: number
}
export interface SessionSearchResult extends Session {
  snippet: string | null
}
export interface Settings {
  effort: string
  theme: 'dark' | 'light' | 'system'
  model: string
  access: Access
  voiceLanguage: 'ru' | 'en' | 'uk'
  voiceAuto: boolean
  voiceSend: boolean
  voiceParagraphs: boolean
  showBrowser: boolean
}
export interface Attachment {
  id: string
  name: string
  mediaType: string
  width: number
  height: number
  size: number
}
export type ImagePart = Omit<Attachment, 'id'> & { type: 'image'; attachmentId: string }
export interface FilePart {
  type: 'file'
  path: string
  content: string
  truncated: boolean
  size: number
}
export interface Command {
  name: string
  description: string
  argumentHint: string
  scope: 'global' | 'project'
  body: string
}
export interface ImportResult {
  added: Attachment[]
  errors: string[]
}
export interface ToolImage {
  mediaType: string
  dataUrl: string
  name?: string
}
export interface UndoFile {
  path: string
  change: 'created' | 'modified' | 'deleted'
  conflict: boolean
}
export interface UndoInfo {
  runId?: string | null
  files: UndoFile[]
}
export interface UndoSkipped {
  path: string
  reason: string
}
export interface UndoResult {
  reverted: string[]
  skipped: UndoSkipped[]
  info: UndoInfo
}
export type TodoStatus = 'pending' | 'in_progress' | 'completed' | 'cancelled'
export type TodoPriority = 'high' | 'medium' | 'low'
export interface Todo {
  id: string
  content: string
  status: TodoStatus
  priority: TodoPriority
}
export interface QuestionOption {
  label: string
  description: string
}
export interface QuestionSpec {
  header: string
  question: string
  options: QuestionOption[]
  multiple: boolean
}
export interface QuestionAnswer {
  question: string
  answers: string[]
}
export type McpStatus = 'disabled' | 'connecting' | 'reconnecting' | 'ready' | 'error'
export type McpKeyValue = { key: string; value: string }
export type McpTool = { name: string; description: string }
export type McpRef = { server: string; tool: string }
export interface McpImportResult {
  imported: number
  updated: number
  errors: { name: string; error: string }[]
}
export interface McpInput {
  id?: string
  name: string
  enabled: boolean
  transport: 'stdio' | 'http'
  command: string
  args: string[]
  env: McpKeyValue[]
  url: string
  headers: McpKeyValue[]
  disabledTools: string[]
}
export interface McpServer extends McpInput {
  id: string
  status: McpStatus
  toolsCount: number
  tools: McpTool[]
  error: string | null
  log: string | null
}

export type ChildActivity =
  | { kind: 'text' | 'reasoning'; text: string }
  | {
      kind: 'tool'
      mcp?: McpRef
      callId: string
      name: string
      args: Record<string, unknown>
      output?: string
      isError?: boolean
      running?: boolean
    }
export interface Tool {
  mcp?: McpRef
  callId: string
  name: string
  args: Record<string, unknown>
  output?: string
  diff?: string
  isError?: boolean
  running?: boolean
  images?: ToolImage[]
  child?: ChildActivity[]
}
export type Part =
  | { type: 'text' | 'reasoning' | 'error'; text: string }
  | ImagePart
  | FilePart
  | ({ type: 'tool_call' | 'tool_result' } & Tool)
export interface Message {
  model?: string | null
  id: string
  role: 'user' | 'assistant'
  parts: Part[]
  createdAt: number
  status?: 'queued' | 'sent'
}
export interface AgentEvent extends Partial<Tool> {
  images?: ToolImage[]
  requestId?: string
  root?: string
  questions?: QuestionSpec[]
  todos?: Todo[]
  taskId?: string
  context?: ContextState
  type:
    | 'run_started'
    | 'message_injected'
    | 'text_delta'
    | 'reasoning_delta'
    | 'tool_start'
    | 'tool_output'
    | 'tool_end'
    | 'run_finished'
    | 'account_switch'
    | 'usage'
    | 'approval'
    | 'question'
    | 'todo_update'
    | 'context'
    | 'session_title'
  sessionId: string
  runId: string
  messageId?: string
  model?: string
  title?: string
  delta?: string
  chunk?: string
  error?: string
  status?: 'ok' | 'cancelled' | 'error'
  fromEmail?: string
  toEmail?: string
  reason?: string
  usage?: { total_tokens: number }
}

export interface GitBranch {
  name: string
  current: boolean
}

export type GitChange = '' | 'modified' | 'added' | 'deleted' | 'renamed' | 'copied' | 'conflicted' | 'untracked'

export interface GitFile {
  path: string
  oldPath: string | null
  index: GitChange
  worktree: GitChange
}

export interface GitStatus {
  repo: boolean
  root: string | null
  branch: string | null
  detached: boolean
  head: string | null
  upstream: string | null
  ahead: number
  behind: number
  hasCommits: boolean
  remote: string | null
  branches: GitBranch[]
  files: GitFile[]
}

export interface GitDiff {
  text: string
  binary: boolean
  truncated: boolean
}
