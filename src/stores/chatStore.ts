import { create } from 'zustand'
import { call } from '../lib/ipc'
import { forgetAttachment } from '../lib/attachments'
import { undoSummary } from '../lib/undo'
import type {
  AgentEvent,
  Attachment,
  ContextState,
  Message,
  Part,
  QuestionAnswer,
  Todo,
  UndoInfo,
  UndoResult,
} from '../lib/types'

type Chat = {
  messages: Message[]
  queue: (Message & { delivering?: boolean })[]
  attachments: Attachment[]
  todos: Todo[]
  run?: string
  draft: string
  tokens?: number
  context?: ContextState
  pending?: boolean
  approval?: AgentEvent
  question?: AgentEvent
  undo?: UndoInfo | null
  undoBusy?: boolean
}
export const blank: Chat = {
  messages: [],
  queue: [],
  draft: '',
  attachments: [],
  todos: [],
}
interface Chats {
  chats: Record<string, Chat>
  notice: string
  notify: (e: unknown) => void
  patch: (id: string, data: Partial<Chat>) => void
  event: (e: AgentEvent) => void
  send: (id: string, text: string, model: string) => Promise<void>
  addAttachments: (id: string, added: Attachment[]) => void
  removeAttachment: (id: string, attachmentId: string) => Promise<void>
  queueSend: (id: string, messageId: string) => Promise<void>
  queueDelete: (id: string, messageId: string) => Promise<void>
  queueEdit: (id: string, messageId: string, text: string) => Promise<boolean>
  loadUndo: (id: string) => Promise<void>
  undoLast: (id: string) => Promise<void>
  answerQuestion: (
    id: string,
    requestId: string,
    answers: QuestionAnswer[] | null,
  ) => Promise<void>
}
let timer: number
function message(role: Message['role'], parts: Part[]): Message {
  return { role, parts, id: crypto.randomUUID(), createdAt: Date.now() / 1000, status: 'sent' }
}
function mergeAttachments(files: Attachment[], current: Attachment[]): Attachment[] {
  const seen = new Set(files.map((f) => f.id))
  return [...files, ...current.filter((a) => !seen.has(a.id))]
}
function lastIndex<T>(items: T[], test: (item: T) => boolean): number {
  for (let i = items.length - 1; i >= 0; i--) if (test(items[i])) return i
  return -1
}
export const useChat = create<Chats>((set, get) => ({
  chats: {},
  notice: '',
  notify: (e) => {
    clearTimeout(timer)
    set({ notice: String(e) })
    timer = window.setTimeout(() => set({ notice: '' }), 5500)
  },
  patch: (id, data) =>
    set((s) => ({ chats: { ...s.chats, [id]: { ...(s.chats[id] ?? blank), ...data } } })),
  async send(id, text, model) {
    const chat = get().chats[id] ?? blank
    const files = chat.attachments ?? []
    const trimmed = text.trim()
    if (!trimmed && !files.length) return
    const messageId = crypto.randomUUID()
    const parts: Part[] = []
    if (trimmed) parts.push({ type: 'text', text })
    for (const a of files)
      parts.push({
        type: 'image',
        attachmentId: a.id,
        name: a.name,
        mediaType: a.mediaType,
        width: a.width,
        height: a.height,
        size: a.size,
      })
    const user: Message = { ...message('user', parts), id: messageId }
    const attachments = files.map((a) => a.id)
    const queue = chat.queue ?? []
    if (chat.run || chat.pending || queue.length) {
      get().patch(id, {
        draft: '',
        attachments: [],
        queue: [...queue, { ...user, status: 'queued', delivering: true }],
      })
      try {
        const result = await call<{ status: string }>('send_message', {
          sessionId: id, messageId, text, model, attachments,
        })
        if (result.status === 'queued') {
          const current = get().chats[id]
          if (current)
            get().patch(id, {
              queue: current.queue.map((m) => (m.id === messageId ? { ...m, delivering: false } : m)),
            })
        }
      } catch (e) {
        const current = get().chats[id] ?? blank
        get().patch(id, {
          queue: (current.queue ?? []).filter((m) => m.id !== messageId),
          draft: current.draft || text,
          attachments: mergeAttachments(files, current.attachments ?? []),
        })
        get().notify(e)
      }
      return
    }
    const assistant = { ...message('assistant', []), model }
    get().patch(id, {
      pending: true,
      draft: '',
      attachments: [],
      messages: [...chat.messages, user, assistant],
    })
    try {
      const result = await call<{ status?: string }>('send_message', {
        sessionId: id,
        messageId,
        text,
        model,
        attachments,
      })
      if (result?.status === 'queued') {
        const current = get().chats[id] ?? blank
        get().patch(id, {
          pending: false,
          messages: current.messages.filter((m) => m.id !== messageId && m.id !== assistant.id),
          queue: [...(current.queue ?? []), { ...user, status: 'queued' }],
        })
      }
    } catch (e) {
      const current = get().chats[id] ?? blank
      get().patch(id, {
        pending: false,
        draft: current.draft || text,
        attachments: mergeAttachments(files, current.attachments ?? []),
        messages: current.messages.filter((m) => m.id !== messageId && m.id !== assistant.id),
      })
      get().notify(e)
    }
  },
  addAttachments(id, added) {
    if (!added.length) return
    const chat = get().chats[id] ?? blank
    const next = [...(chat.attachments ?? [])]
    for (const a of added) if (!next.some((x) => x.id === a.id)) next.push(a)
    get().patch(id, { attachments: next })
  },
  async removeAttachment(id, attachmentId) {
    const chat = get().chats[id] ?? blank
    if (!chat.attachments?.some((a) => a.id === attachmentId)) return
    get().patch(id, { attachments: chat.attachments.filter((a) => a.id !== attachmentId) })
    try {
      await call('attachments_remove', { id: attachmentId })
      forgetAttachment(attachmentId)
    } catch (e) {
      if (get().chats[id]) get().addAttachments(id, chat.attachments.filter((a) => a.id === attachmentId))
      get().notify(e)
    }
  },
  async queueSend(id, messageId) {
    try {
      await call('queue_send', { sessionId: id, messageId })
    } catch (e) {
      get().notify(e)
    }
  },
  async queueDelete(id, messageId) {
    try {
      await call('queue_delete', { sessionId: id, messageId })
      const chat = get().chats[id]
      if (chat) {
        const removed = chat.queue.find((m) => m.id === messageId)
        for (const part of removed?.parts ?? [])
          if (part.type === 'image') forgetAttachment(part.attachmentId)
        get().patch(id, { queue: chat.queue.filter((m) => m.id !== messageId) })
      }
    } catch (e) {
      get().notify(e)
    }
  },
  async queueEdit(id, messageId, text) {
    try {
      await call('queue_edit', { sessionId: id, messageId, text })
      const chat = get().chats[id]
      if (chat)
        get().patch(id, {
          queue: (chat.queue ?? []).map((m) => {
            if (m.id !== messageId) return m
            // Image-only queued messages gain a text part; the backend appends
            // it after existing parts, so mirror that order here.
            const hasText = m.parts.some((p) => p.type === 'text')
            return {
              ...m,
              parts: hasText
                ? m.parts.map((p) => (p.type === 'text' ? { ...p, text } : p))
                : [...m.parts, { type: 'text' as const, text }],
            }
          }),
        })
      return true
    } catch (e) {
      get().notify(e)
      return false
    }
  },
  async loadUndo(id) {
    try {
      const info = await call<UndoInfo>('undo_info', { sessionId: id })
      if (get().chats[id]) get().patch(id, { undo: info })
    } catch {
      // Undo is optional UI state; a failed refresh must not disturb the chat.
    }
  },
  async undoLast(id) {
    const chat = get().chats[id] ?? blank
    const runId = chat.undo?.runId
    if (!runId || chat.run || chat.pending || chat.undoBusy) return
    get().patch(id, { undoBusy: true })
    try {
      const result = await call<UndoResult>('undo_turn', { sessionId: id, runId })
      if (!get().chats[id]) return
      get().patch(id, { undo: result.info, undoBusy: false })
      get().notify(undoSummary(result))
    } catch (e) {
      if (get().chats[id]) get().patch(id, { undoBusy: false })
      get().notify(e)
      void get().loadUndo(id)
    }
  },
  async answerQuestion(id, requestId, answers) {
    await call('answer_question', { requestId, answers })
    const chat = get().chats[id]
    if (chat?.question?.requestId === requestId) get().patch(id, { question: undefined })
  },
  event(e) {
    const id = e.sessionId,
      chat = get().chats[id]
    if (!chat) return
    const update = (data: Partial<Chat>) => get().patch(id, data)
    if (e.type === 'todo_update') return update({ todos: e.todos ?? [] })
    if (e.type === 'run_started' || e.type === 'message_injected') {
      if (e.type === 'message_injected' && e.runId !== chat.run) return
      let messages = chat.messages
      let queue = chat.queue ?? []
      if (e.messageId) {
        const queued = queue.find((m) => m.id === e.messageId)
        if (queued) {
          queue = queue.filter((m) => m.id !== queued.id)
          const tail = messages.at(-1)
          if (tail?.role === 'assistant' && !tail.parts.length) messages = messages.slice(0, -1)
          messages = [
            ...messages,
            { ...queued, status: 'sent' },
            { ...message('assistant', []), model: e.model },
          ]
        } else if (e.type === 'run_started') {
          const index = messages.findIndex((m) => m.id === e.messageId)
          const next = index >= 0 ? messages[index + 1] : undefined
          if (index >= 0 && (!next || next.role !== 'assistant')) {
            messages = [
              ...messages.slice(0, index + 1),
              { ...message('assistant', []), model: e.model },
              ...messages.slice(index + 1),
            ]
          }
        }
      }
      return update({ run: e.runId, pending: false, queue, messages })
    }
    // Manual `/compact` runs outside a chat turn (its run id is not stored on
    // the chat), so accept context updates while idle, but still ignore events
    // from another run while a reply is active.
    if (e.type === 'context') {
      if (chat.run && chat.run !== e.runId) return
      if (e.context) update({ context: e.context })
      return
    }
    if (chat.run !== e.runId) return
    if (e.type === 'approval') return update({ approval: e })
    if (e.type === 'question') return update({ question: e })
    if (e.type === 'usage') {
      // A child agent's usage is not the parent answer's total.
      if (!e.taskId) update({ tokens: e.usage?.total_tokens })
      return
    }
    if (e.type === 'account_switch')
      return get().notify(`${e.reason} на ${e.fromEmail} — переключение на ${e.toEmail}`)
    // A tool (including a child agent) may still be running above a follow-up.
    const messages = chat.messages.slice()
    const owner = e.taskId ?? (e.type === 'tool_output' || e.type === 'tool_end' ? e.callId : undefined)
    const messageIndex = owner
      ? lastIndex(messages, (m) =>
          m.parts.some((part) => part.type === 'tool_call' && part.callId === owner),
        )
      : messages.length - 1
    const last = messages[messageIndex]
    if (!last) return
    const parts = last.parts.slice(),
      p = parts.at(-1)
    // Events from a child `task` run carry taskId (the parent tool callId) and
    // feed the nested progress of that tool card instead of the chat message.
    if (e.taskId) {
      const index = lastIndex(parts, (x) => x.type === 'tool_call' && x.callId === e.taskId)
      const tool = index >= 0 ? parts[index] : undefined
      if (tool?.type !== 'tool_call') return
      const child = (tool.child ?? []).slice()
      if (e.type === 'text_delta' || e.type === 'reasoning_delta') {
        const kind = e.type === 'text_delta' ? 'text' : 'reasoning'
        const tail = child.at(-1)
        if (tail?.kind === kind) {
          child[child.length - 1] = { kind, text: tail.text + (e.delta ?? '') }
        } else {
          child.push({ kind, text: e.delta ?? '' })
        }
      } else if (e.type === 'tool_start') {
        child.push({
          kind: 'tool',
          mcp: e.mcp,
          callId: e.callId ?? '',
          name: e.name ?? '',
          args: e.args ?? {},
          running: true,
        })
      } else if (e.type === 'tool_output' || e.type === 'tool_end') {
        const at = lastIndex(child, (x) => x.kind === 'tool' && x.callId === e.callId)
        const item = at >= 0 ? child[at] : undefined
        if (item?.kind !== 'tool') return
        child[at] =
          e.type === 'tool_output'
            ? { ...item, output: (item.output ?? '') + (e.chunk ?? '') }
            : { ...item, running: false, output: e.output, isError: e.isError }
      } else {
        return
      }
      parts[index] = { ...tool, child }
      messages[messageIndex] = { ...last, parts }
      update({ messages })
      return
    }
    switch (e.type) {
      case 'text_delta':
      case 'reasoning_delta': {
        const type = e.type === 'text_delta' ? 'text' : 'reasoning'
        if (p?.type === type) parts[parts.length - 1] = { type, text: p.text + (e.delta ?? '') }
        else parts.push({ type, text: e.delta ?? '' })
        break
      }
      case 'tool_start':
        parts.push({
          type: 'tool_call',
          mcp: e.mcp,
          name: e.name!,
          args: e.args!,
          callId: e.callId!,
          running: true,
        })
        break
      case 'tool_output':
      case 'tool_end':
        if (p?.type === 'tool_call' && p.callId === e.callId) {
          parts[parts.length - 1] =
            e.type === 'tool_output'
              ? { ...p, output: (p.output ?? '') + e.chunk }
              : {
                  ...p,
                  running: false,
                  output: e.output,
                  diff: e.diff,
                  isError: e.isError,
                  images: e.images,
                }
        }
        break
      case 'run_finished':
        if (e.error) {
          parts.push({ type: 'error', text: e.error })
          get().notify(e.error)
        }
        if (e.status === 'cancelled') parts.push({ type: 'error', text: 'Генерация остановлена' })
        // A stop during summarization leaves the compacting flag set otherwise.
        update({
          run: undefined,
          queue: chat.queue.map((m) => ({ ...m, delivering: false })),
          pending: false,
          approval: undefined,
          question: undefined,
          ...(chat.context?.compacting
            ? { context: { ...chat.context, compacting: false } }
            : {}),
        })
        // File changes of this turn are journaled, so refresh the undo action.
        void get().loadUndo(id)
        break
      default:
        return
    }
    messages[messageIndex] = { ...last, parts }
    update({ messages })
  },
}))
export const notify = (e: unknown) => useChat.getState().notify(e)
export const cancel = (runId: string) => call('cancel_run', { runId }).catch(notify)
