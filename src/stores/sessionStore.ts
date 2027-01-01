import { create } from 'zustand'
import type {
  Message,
  Part,
  Session,
  SessionSearchResult,
  Todo,
  UndoInfo,
  Workspace,
} from '../lib/types'
import { emptyHistory, move, prune, visit, type History } from '../lib/sessionHistory'
import { call } from '../lib/ipc'
import { forgetAttachment } from '../lib/attachments'
import { notify, useChat } from './chatStore'
import { useSettings } from './settingsStore'

interface Sessions {
  workspace?: Workspace
  workspaces: Workspace[]
  sessions: Session[]
  id: string
  model: string
  loading: boolean
  query: string
  results: SessionSearchResult[]
  searching: boolean
  searchError: string
  init: () => Promise<void>
  pick: () => Promise<void>
  project: (w: Workspace, target?: string) => Promise<void>
  history: History
  navigate: (delta: -1 | 1) => void
  activate: (id: string, history?: History) => Promise<void>
  refresh: () => Promise<void>
  create: () => Promise<void>
  rename: (sessionId: string, title: string) => Promise<void>
  remove: (sessionId: string) => Promise<void>
  fork: (sessionId: string, messageId?: string) => Promise<void>
  setQuery: (query: string) => void
  search: (query: string) => Promise<void>
  setTitle: (sessionId: string, title: string) => void
  effort: string
  select: (model: string, effort?: string) => void
}
function merge(messages: Message[]) {
  const result: Message[] = []
  for (const m of messages) {
    const parts: Part[] = []
    for (const p of m.parts) {
      const last = parts.at(-1)
      if (p.type === 'tool_result' && last?.type === 'tool_call' && p.callId === last.callId)
        Object.assign(last, {
          output: p.output,
          isError: p.isError,
          diff: p.diff,
          images: p.images,
        })
      else parts.push(p)
    }
    const prev = result.at(-1)
    if (prev?.role === 'assistant' && m.role === 'assistant' && prev.model === m.model)
      prev.parts.push(...parts)
    else result.push({ ...m, parts })
  }
  return result
}
// Restores the persisted plan of a chat that was not loaded yet. When the chat
// is already in memory the live state is newer than the database snapshot.
function handleTodos(id: string, todos: Todo[]) {
  const chat = useChat.getState().chats[id]
  if (!chat) useChat.getState().patch(id, { todos })
}
type StoredContext = { tokens: number; limit: number; compacted: boolean }
// Restores the saved context meter after a restart. A live run keeps its own
// state (a running compaction must not be overwritten by the database).
function handleContext(id: string, data: StoredContext | null) {
  if (!data || data.tokens <= 0) return
  const chat = useChat.getState().chats[id]
  if (chat?.context?.compacting) return
  useChat.getState().patch(id, {
    context: {
      tokens: data.tokens,
      limit: data.limit,
      compacted: data.compacted,
      compacting: false,
    },
  })
}
export const useSessions = create<Sessions>((set, get) => ({
  workspaces: [],
  sessions: [],
  history: emptyHistory,
  navigate(delta) {
    const { history, activate } = get()
    const next = move(history, delta)
    if (next !== history) void activate(next.ids[next.index], next)
  },
  id: '',
  model: useSettings.getState().value.model,
  loading: false,
  query: '',
  results: [],
  searching: false,
  searchError: '',
  effort: 'medium',
  select(model, effort = get().effort) {
    const sessionId = get().id
    set((s) => ({
      model,
      effort,
      sessions: s.sessions.map((row) => (row.id === sessionId ? { ...row, model, effort } : row)),
    }))
    if (!sessionId) return
    void call('sessions_model', { sessionId, model, effort }).catch(notify)
  },
  async init() {
    const workspaces = await call<Workspace[]>('workspace_list')
    set({ workspaces, model: useSettings.getState().value.model })
    await get().refresh()
    const rows = get().sessions
    const last = localStorage.lastSession ?? localStorage['session:' + localStorage.workspace]
    const first = rows.find((s) => s.id === last) ?? rows[0]
    if (first) await get().activate(first.id)
    else await get().create()
  },
  async pick() {
    try {
      const target = get().id
      const w = await call<Workspace | null>('workspace_pick')
      if (!w) return
      set({
        workspaces: [w, ...get().workspaces.filter((p) => p.id !== w.id)].sort(
          (a, b) => Number(b.isDefault) - Number(a.isDefault),
        ),
      })
      await get().project(w, target)
    } catch (e) {
      notify(e)
    }
  },
  async refresh() {
    const sessions = await call<Session[]>('sessions_list')
    set((s) => ({ sessions, history: prune(s.history, sessions) }))
  },
  async project(workspace, sessionId = get().id) {
    try {
      const workspaceId = workspace.id
      if (!sessionId) {
        const id = await call<string>('sessions_create', { workspaceId })
        await get().refresh()
        return get().activate(id)
      }
      await call('sessions_workspace', { sessionId, workspaceId })
      if (get().id === sessionId) set({ workspace })
      await get().refresh()
    } catch (e) {
      notify(e)
    }
  },
  async activate(id, history) {
    const row = get().sessions.find((s) => s.id === id)
    if (!row) return
    localStorage.lastSession = id
    set({
      id,
      history: history ?? visit(get().history, id),
      model: row.model,
      effort: row.effort,
      workspace:
        get().workspaces.find((w) => w.id === row.workspaceId) ??
        get().workspaces.find((w) => w.isDefault),
      loading: true,
    })
    try {
      const cached = useChat.getState().chats[id]
      const [loaded, todos, context, undo] = await Promise.all([
        cached ? null : call<Message[]>('sessions_messages', { sessionId: id }),
        call<Todo[]>('todos_list', { sessionId: id }).catch(() => cached?.todos ?? []),
        call<StoredContext>('context_get', { sessionId: id }).catch(() => null),
        call<UndoInfo>('undo_info', { sessionId: id }).catch(() => null),
      ])
      handleTodos(id, todos)
      handleContext(id, context)
      if (undo) useChat.getState().patch(id, { undo })
      if (loaded) {
        const merged = merge(loaded)
        useChat.getState().patch(id, {
          messages: merged.filter((m) => m.status !== 'queued'),
          queue: merged.filter((m) => m.status === 'queued'),
        })
      }
    } catch (e) {
      notify(e)
      if (get().id === id) set({ id: '' })
    } finally {
      if (get().id === id) set({ loading: false })
    }
  },
  async create() {
    const workspaceId = get().workspace?.id ?? null
    try {
      const id = await call<string>('sessions_create', { workspaceId })
      await get().refresh()
      await get().activate(id)
    } catch (e) {
      notify(e)
      set({ loading: false })
    }
  },
  async rename(sessionId, title) {
    try {
      await call('sessions_rename', { sessionId, title })
      await get().refresh()
      if (get().query.trim()) void get().search(get().query)
    } catch (e) {
      notify(e)
    }
  },
  async remove(sessionId) {
    try {
      await call('sessions_delete', { sessionId })
      const chat = useChat.getState().chats[sessionId]
      if (chat) {
        for (const file of chat.attachments) forgetAttachment(file.id)
        for (const message of [...chat.messages, ...chat.queue])
          for (const part of message.parts)
            if (part.type === 'image') forgetAttachment(part.attachmentId)
      }
      useChat.setState((s) => {
        const chats = { ...s.chats }
        delete chats[sessionId]
        return { chats }
      })
      await get().refresh()
      if (get().query.trim()) void get().search(get().query)
      if (sessionId === get().id) {
        const first = get().sessions[0]
        if (first) await get().activate(first.id)
        else await get().create()
      }
    } catch (e) {
      notify(e)
    }
  },
  async fork(sessionId, messageId) {
    try {
      const id = await call<string>('sessions_fork', {
        sessionId,
        messageId: messageId ?? null,
      })
      set({ query: '', results: [], searching: false, searchError: '' })
      await get().refresh()
      await get().activate(id)
    } catch (e) {
      notify(e)
    }
  },
  setQuery(query) {
    set({
      query,
      results: [],
      searching: query.trim() !== '',
      searchError: '',
    })
  },
  async search(query) {
    const needle = query.trim()
    if (!needle) {
      set({ results: [], searching: false, searchError: '' })
      return
    }
    set({ searching: true, searchError: '' })
    try {
      const results = await call<SessionSearchResult[]>('sessions_search', { query: needle })
      if (get().query.trim() !== needle) return
      set({ results, searching: false, searchError: '' })
    } catch (e) {
      if (get().query.trim() !== needle) return
      set({
        results: [],
        searching: false,
        searchError: e instanceof Error ? e.message : String(e),
      })
    }
  },
  setTitle(sessionId, title) {
    if (!title) return
    set((s) => ({
      sessions: s.sessions.map((row) => (row.id === sessionId ? { ...row, title } : row)),
      results: s.results.map((row) => (row.id === sessionId ? { ...row, title } : row)),
    }))
  },
}))
