import { ArrowUp, Square, Mic, Check, X } from 'lucide-react'
import { microphone, useVoice } from '../stores/voiceStore'
import { VoicePreview } from './VoicePreview'
import { AccessPicker, Approval } from './AccessPicker'
import { useLayoutEffect, useRef } from 'react'
import { blank, cancel, useChat } from '../stores/chatStore'
import { ModelPicker, EffortPicker } from './ModelPicker'
import { QueuePanel } from './QueuePanel'
import { useSessions } from '../stores/sessionStore'
import type { Model } from '../lib/types'
import { call } from '../lib/ipc'
import { notify } from '../stores/chatStore'

export function Composer({
  id,
  disabled,
  model,
  models,
  select,
}: {
  id: string
  disabled: boolean
  model: string
  models: Model[]
  select: (s: string, effort?: string) => void
}) {
  const effort = useSessions((s) => s.effort)
  const { draft, run, pending, approval } = useChat((s) => s.chats[id] ?? blank)
  const phase = useVoice((s) => s.state),
    active = phase !== 'idle',
    recording = phase === 'recording'
  const access = useSessions((s) => s.sessions.find((row) => row.id === id)?.access ?? 'ask')
  const ref = useRef<HTMLTextAreaElement>(null)
  const set = (draft: string) => useChat.getState().patch(id, { draft })
  const send = () => {
    if (!disabled && !active && draft.trim()) void useChat.getState().send(id, draft, model)
  }
  useLayoutEffect(() => {
    const box = ref.current!
    box.style.height = 'auto'
    box.style.height = box.scrollHeight + 'px'
  }, [draft])
  useLayoutEffect(() => {
    if (!disabled && !active) ref.current?.focus()
  }, [id, disabled, active])
  return (
    <div className="composer-wrap">
      {approval && <Approval key={approval.requestId} event={approval} />}
      <QueuePanel id={id} disabled={disabled} />
      <div className="composer column">
        <textarea
          ref={ref}
          rows={2}
          value={draft}
          disabled={disabled}
          aria-label="Сообщение"
          placeholder="Опишите задачу…"
          onChange={(e) => set(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
              e.preventDefault()
              send()
            }
          }}
        />
        <VoicePreview />
        <div className="composer-actions">
          <ModelPicker {...{ model, models, select }} />
          <EffortPicker model={model} value={effort} select={(v) => select(model, v)} />
          <AccessPicker
            key={id}
            disabled={!!run || pending}
            value={access}
            select={(access) => {
              void call('sessions_access', { sessionId: id, access })
                .then(useSessions.getState().refresh)
                .catch(notify)
            }}
          />
          <button
            className={'icon mic ml-auto ' + (recording ? 'live' : '')}
            disabled={!active && disabled}
            aria-pressed={active}
            title={
              recording
                ? 'Завершить диктовку'
                : active
                  ? 'Отменить диктовку'
                  : 'Диктовать сообщение'
            }
            onClick={() => microphone(id)}
          >
            {recording ? <Check /> : active ? <X /> : <Mic />}
          </button>
          {run && (
            <button
              className="stop"
              onClick={() => cancel(run)}
              title="Остановить (Esc)"
              aria-label="Остановить генерацию"
            >
              <Square fill="currentColor" />
            </button>
          )}
          <button
            className="send"
            title={run || pending ? 'В очередь (Enter)' : 'Отправить (Enter)'}
            aria-label={run || pending ? 'Поставить сообщение в очередь' : 'Отправить сообщение'}
            onClick={send}
            disabled={disabled || !draft.trim() || active}
          >
            <ArrowUp />
          </button>
        </div>
      </div>
    </div>
  )
}
