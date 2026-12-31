import { create } from 'zustand'
import { call } from '../lib/ipc'
import type { AgentEvent, Message, Part } from '../lib/types'

type Chat = {
  messages: Message[]
  run?: string
  draft: string
  tokens?: number
  pending?: boolean
  approval?: AgentEvent
}
export const blank: Chat = { messages: [], draft: '' }
interface Chats {
  chats: Record<string, Chat>
  notice: string
  notify: (e: unknown) => void
  patch: (id: string, data: Partial<Chat>) => void
  event: (e: AgentEvent) => void
  send: (id: string, text: string, model: string) => Promise<void>
}
let timer: number
function message(role: Message['role'], parts: Part[]): Message {
  return { role, parts, id: crypto.randomUUID(), createdAt: Date.now() / 1000 }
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
    if (chat.run || chat.pending || !text.trim()) return
    get().patch(id, {
      pending: true,
      draft: '',
      messages: [
        ...chat.messages,
        message('user', [{ type: 'text', text }]),
        { ...message('assistant', []), model },
      ],
    })
    try {
      await call('send_message', { sessionId: id, text, model })
    } catch (e) {
      get().patch(id, { pending: false, draft: text, messages: chat.messages })
      get().notify(e)
    }
  },
  event(e) {
    const id = e.sessionId,
      chat = get().chats[id]
    if (!chat) return
    const update = (data: Partial<Chat>) => get().patch(id, data)
    if (e.type === 'run_started') return update({ run: e.runId, pending: false })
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
