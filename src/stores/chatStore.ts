import { create } from 'zustand'
import { call } from '../lib/ipc'
import type { AgentEvent, Message, Part } from '../lib/types'

type Chat = {
  messages: Message[]
  queue: Message[]
  run?: string
  draft: string
  tokens?: number
  pending?: boolean
  approval?: AgentEvent
}
export const blank: Chat = { messages: [], queue: [], draft: '' }
interface Chats {
  chats: Record<string, Chat>
  notice: string
  notify: (e: unknown) => void
  patch: (id: string, data: Partial<Chat>) => void
  event: (e: AgentEvent) => void
  send: (id: string, text: string, model: string) => Promise<void>
  queueSend: (id: string, messageId: string) => Promise<void>
  queueDelete: (id: string, messageId: string) => Promise<void>
  queueEdit: (id: string, messageId: string, text: string) => Promise<boolean>
}
let timer: number
function message(role: Message['role'], parts: Part[]): Message {
  return { role, parts, id: crypto.randomUUID(), createdAt: Date.now() / 1000, status: 'sent' }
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
    if (!text.trim()) return
    const messageId = crypto.randomUUID()
    const user: Message = {
      ...message('user', [{ type: 'text', text }]),
      id: messageId,
    }
    const queue = chat.queue ?? []
    if (chat.run || chat.pending || queue.length) {
      get().patch(id, { draft: '', queue: [...queue, { ...user, status: 'queued' }] })
      try {
        await call('send_message', { sessionId: id, messageId, text, model })
      } catch (e) {
        const current = get().chats[id] ?? blank
        get().patch(id, {
          queue: (current.queue ?? []).filter((m) => m.id !== messageId),
          draft: current.draft || text,
        })
        get().notify(e)
      }
      return
    }
    const assistant = { ...message('assistant', []), model }
    get().patch(id, {
      pending: true,
      draft: '',
      messages: [...chat.messages, user, assistant],
    })
    try {
      const result = await call<{ status?: string }>('send_message', {
        sessionId: id,
        messageId,
        text,
        model,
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
        messages: current.messages.filter((m) => m.id !== messageId && m.id !== assistant.id),
      })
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
      if (chat) get().patch(id, { queue: (chat.queue ?? []).filter((m) => m.id !== messageId) })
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
          queue: (chat.queue ?? []).map((m) =>
            m.id === messageId
              ? {
                  ...m,
                  parts: m.parts.map((p) => (p.type === 'text' ? { ...p, text } : p)),
                }
              : m,
          ),
        })
      return true
    } catch (e) {
      get().notify(e)
      return false
    }
  },
  event(e) {
    const id = e.sessionId,
      chat = get().chats[id]
    if (!chat) return
    const update = (data: Partial<Chat>) => get().patch(id, data)
    if (e.type === 'run_started') {
      let messages = chat.messages
      let queue = chat.queue ?? []
      if (e.messageId) {
        const queued = queue.find((m) => m.id === e.messageId)
        if (queued) {
          queue = queue.filter((m) => m.id !== queued.id)
          messages = [
            ...messages,
            { ...queued, status: 'sent' },
            { ...message('assistant', []), model: e.model },
          ]
        } else {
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
    if (chat.run !== e.runId) return
    if (e.type === 'approval') return update({ approval: e })
    if (e.type === 'usage') return update({ tokens: e.usage?.total_tokens })
    if (e.type === 'account_switch')
      return get().notify(`${e.reason} на ${e.fromEmail} — переключение на ${e.toEmail}`)
    const messages = chat.messages.slice(),
      last = messages.at(-1)
    if (!last) return
    const parts = last.parts.slice(),
      p = parts.at(-1)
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
              : { ...p, running: false, output: e.output, diff: e.diff, isError: e.isError }
        }
        break
      case 'run_finished':
        if (e.error) {
          parts.push({ type: 'error', text: e.error })
          get().notify(e.error)
        }
        if (e.status === 'cancelled') parts.push({ type: 'error', text: 'Генерация остановлена' })
        update({ run: undefined, pending: false, approval: undefined })
        break
      default:
        return
    }
    messages[messages.length - 1] = { ...last, parts }
    update({ messages })
  },
}))
export const notify = (e: unknown) => useChat.getState().notify(e)
export const cancel = (runId: string) => call('cancel_run', { runId }).catch(notify)
