import { create } from 'zustand'
import { listen } from '@tauri-apps/api/event'
import { call } from '../lib/ipc'
import { notify, useChat } from './chatStore'
import { useSessions } from './sessionStore'
import { useSettings } from './settingsStore'
import { useAccounts } from './accountStore'

type Status = 'loading' | 'downloading' | 'recording' | 'processing' | 'idle'
type Progress = { id: string; state: Status; file?: string; bytes?: number; total?: number }
type Voice = Progress & { session: string; partial: string; language?: string; autoSend: boolean }
const idle: Voice = { id: '', state: 'idle', session: '', partial: '', autoSend: false }
export const useVoice = create<Voice>(() => idle)

export function cancelVoice() {
  if (!useVoice.getState().id) return false
  // Ignore any final transcript already in the IPC queue.
  useVoice.setState(idle, true)
  void call('voice_cancel').catch(notify)
  return true
}
export async function microphone(session: string) {
  const { state } = useVoice.getState()
  if (state === 'recording') {
    useVoice.setState({ state: 'processing' })
    try {
      await call('voice_stop')
    } catch (e) {
      cancelVoice()
      notify(e)
    }
    return
  }
  if (state !== 'idle') {
    cancelVoice()
    return
  }
  const id = crypto.randomUUID()
  useVoice.setState({
    id,
    state: 'loading',
    session,
    autoSend: useSettings.getState().value.voiceSend,
  })
  try {
    await call('voice_start', { id })
  } catch (e) {
    if (useVoice.getState().id === id) {
      useVoice.setState(idle, true)
      notify(e)
    }
  }
}

export async function subscribeVoice() {
  const current = (id: string) => id === useVoice.getState().id
  const off = await Promise.all([
    listen<Progress>('voice_state', ({ payload: p }) => {
      if (current(p.id)) useVoice.setState(p.state === 'idle' ? idle : p)
    }),
    listen<{ id: string; text: string; language: string }>('voice_partial', ({ payload: p }) => {
      if (current(p.id)) useVoice.setState({ partial: p.text, language: p.language })
    }),
    listen<{ id: string; message: string }>('voice_error', ({ payload: p }) => {
      if (current(p.id)) {
        useVoice.setState(idle, true)
        notify(p.message)
      }
    }),
    listen<{ id: string; text: string }>('voice_final', ({ payload: p }) => {
      if (!current(p.id)) return
      const { session, autoSend } = useVoice.getState(),
        { id, model } = useSessions.getState()
      useVoice.setState(idle, true)
      if (session !== id || !p.text.trim()) return
      const chat = useChat.getState(),
        before = chat.chats[id]?.draft ?? ''
      const draft = before + (/\S$/.test(before) ? ' ' : '') + p.text
      chat.patch(id, { draft })
      if (autoSend && useAccounts.getState().accounts.some((a) => a.enabled && a.status === 'ok'))
        void chat.send(id, draft, model)
    }),
  ])
  off.push(
    useSessions.subscribe((s) => {
      const voice = useVoice.getState()
      if (voice.id && s.id !== voice.session) cancelVoice()
    }),
  )
  off.push(
    useSettings.subscribe((s) => {
      if (s.tab) cancelVoice()
    }),
  )
  window.addEventListener('pagehide', cancelVoice)
  return () => {
    off.forEach((f) => f())
    window.removeEventListener('pagehide', cancelVoice)
    cancelVoice()
  }
}
