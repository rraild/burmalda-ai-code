import {
  ArrowUp,
  Square,
  Mic,
  Check,
  X,
  Paperclip,
  LoaderCircle,
  ImagePlus,
} from 'lucide-react'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type ClipboardEvent,
} from 'react'
import { microphone, useVoice } from '../stores/voiceStore'
import { VoicePreview } from './VoicePreview'
import { AccessPicker, Approval } from './AccessPicker'
import { blank, cancel, useChat } from '../stores/chatStore'
import { ModelMenu } from './ModelPicker'
import { QueuePanel } from './QueuePanel'
import { PlanPanel } from './PlanPanel'
import { ContextMeter } from './ContextMeter'
import { AttachmentThumb } from './AttachmentThumb'
import { useSessions } from '../stores/sessionStore'
import type { Attachment, ImportResult, Model } from '../lib/types'
import { call, desktop } from '../lib/ipc'
import { notify } from '../stores/chatStore'
import {
  MAX_ATTACHMENTS,
  MAX_SOURCE_BYTES,
  isImageFile,
  readFileAsDataUrl,
} from '../lib/attachments'

function notifyErrors(errors: string[]) {
  if (!errors.length) return
  const lines = errors.slice(0, 4)
  if (errors.length > lines.length) lines.push(`и ещё ${errors.length - lines.length}`)
  notify(lines.join('\n'))
}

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
  const { draft, run, pending, approval, attachments } = useChat((s) => s.chats[id] ?? blank)
  const phase = useVoice((s) => s.state),
    active = phase !== 'idle',
    recording = phase === 'recording'
  const [importing, setImporting] = useState(false)
  const [drop, setDrop] = useState(false)
  const access = useSessions((s) => s.sessions.find((row) => row.id === id)?.access ?? 'ask')
  const ref = useRef<HTMLTextAreaElement>(null)
  const files = attachments ?? []
  const full = files.length >= MAX_ATTACHMENTS
  const set = (draft: string) => useChat.getState().patch(id, { draft })
  const send = () => {
    if (!disabled && !active && (draft.trim() || files.length))
      void useChat.getState().send(id, draft, model)
  }

  const importPaths = useCallback(
    async (paths: string[]) => {
      if (!paths.length || disabled) return
      setImporting(true)
      try {
        const result = await call<ImportResult>('attachments_add_files', {
          sessionId: id,
          paths,
        })
        useChat.getState().addAttachments(id, result.added ?? [])
        notifyErrors(result.errors ?? [])
      } catch (e) {
        notify(e)
      } finally {
        setImporting(false)
      }
    },
    [id, disabled],
  )

  const importFiles = useCallback(
    async (list: File[]) => {
      if (!list.length || disabled) return
      const current = useChat.getState().chats[id]?.attachments ?? []
      const room = Math.max(0, MAX_ATTACHMENTS - current.length)
      const errors: string[] = []
      if (list.length > room)
        errors.push(`К одному сообщению можно прикрепить не больше ${MAX_ATTACHMENTS} изображений`)
      const take = list.slice(0, room)
      if (!take.length) {
        notifyErrors(errors)
        return
      }
      setImporting(true)
      try {
        for (const file of take) {
          const name = file.name || 'Вставка.png'
          if (file.size > MAX_SOURCE_BYTES) {
            errors.push(`${name}: Файл больше 20 МБ`)
            continue
          }
          try {
            const dataUrl = await readFileAsDataUrl(file)
            const added = await call<Attachment>('attachments_add_bytes', {
              sessionId: id,
              name,
              dataBase64: dataUrl,
            })
            useChat.getState().addAttachments(id, [added])
          } catch (e) {
            errors.push(`${name}: ${String(e)}`)
          }
        }
      } finally {
        setImporting(false)
      }
      notifyErrors(errors)
    },
    [id, disabled],
  )

  const pick = async () => {
    if (disabled || importing || full) return
    try {
      const paths = await call<string[]>('attachments_pick')
      if (paths?.length) await importPaths(paths)
    } catch (e) {
      notify(e)
    }
  }

  const onPaste = (e: ClipboardEvent) => {
    const data = e.clipboardData
    if (!data || disabled) return
    const list: File[] = []
    for (const item of Array.from(data.items ?? [])) {
      if (item.kind !== 'file') continue
      const file = item.getAsFile()
      if (file && isImageFile(file)) list.push(file)
    }
    if (!list.length) return
    e.preventDefault()
    void importFiles(list)
  }

  useEffect(() => {
    if (!desktop || disabled) return
    let alive = true
    let off: (() => void) | undefined
    getCurrentWebview()
      .onDragDropEvent((event) => {
        const p = event.payload
        if (p.type === 'enter' || p.type === 'over') setDrop(true)
        else if (p.type === 'drop') {
          setDrop(false)
          if (p.paths?.length) void importPaths(p.paths)
        } else setDrop(false)
      })
      .then((unlisten) => {
        if (alive) off = unlisten
        else unlisten()
      })
      .catch(() => {})
    return () => {
      alive = false
      setDrop(false)
      off?.()
    }
  }, [disabled, importPaths])

  useLayoutEffect(() => {
    const box = ref.current!
    box.style.height = 'auto'
    box.style.height = box.scrollHeight + 'px'
  }, [draft])
  useLayoutEffect(() => {
    if (!disabled && !active) ref.current?.focus()
  }, [id, disabled, active])
  useLayoutEffect(() => {
    setImporting(false)
    setDrop(false)
  }, [id])
  return (
    <div className="composer-wrap">
      {approval && <Approval key={approval.requestId} event={approval} />}
      <PlanPanel key={id} id={id} />
      <QueuePanel id={id} disabled={disabled} />
      <div className="composer column" onPaste={onPaste}>
        {files.length > 0 && (
          <ul className="attachments" aria-label="Прикреплённые изображения">
            {files.map((a, index) => (
              <li key={a.id} className="attachment-chip">
                <AttachmentThumb att={a} variant="chip" />
                <button
                  type="button"
                  className="attachment-remove"
                  onClick={() => {
                    void useChat
                      .getState()
                      .removeAttachment(id, a.id)
                      .then(() => {
                        requestAnimationFrame(() => {
                          const buttons =
                            document.querySelectorAll<HTMLButtonElement>('.attachment-remove')
                          const next =
                            buttons[Math.min(index, buttons.length - 1)] ??
                            document.querySelector<HTMLButtonElement>('.composer .attach')
                          next?.focus()
                        })
                      })
                  }}
                  aria-label={`Убрать ${a.name}`}
                  title="Убрать"
                >
                  <X aria-hidden />
                </button>
              </li>
            ))}
          </ul>
        )}
        <textarea
          ref={ref}
          rows={2}
          value={draft}
          disabled={disabled}
          aria-label="Сообщение"
          placeholder={files.length ? 'Добавьте подпись к изображению…' : 'Опишите задачу…'}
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
          <ModelMenu key={id} {...{ model, models, effort, select }} />
          <AccessPicker
            key={'access:' + id}
            disabled={!!run || pending}
            value={access}
            select={(access) => {
              void call('sessions_access', { sessionId: id, access })
                .then(useSessions.getState().refresh)
                .catch(notify)
            }}
          />
          <ContextMeter key={'context:' + id} id={id} model={model} models={models} />
          <button
            type="button"
            className="icon attach ml-auto"
            disabled={disabled || importing || full}
            aria-label={
              files.length
                ? `Прикрепить изображения (${files.length} из ${MAX_ATTACHMENTS})`
                : 'Прикрепить изображения'
            }
            title={
              full
                ? `Достигнут лимит: ${MAX_ATTACHMENTS} изображений`
                : 'Прикрепить изображения (можно вставить или перетащить)'
            }
            onClick={() => void pick()}
          >
            {importing ? <LoaderCircle className="animate-spin" /> : <Paperclip />}
          </button>
          <button
            type="button"
            className={'icon mic ' + (recording ? 'live' : '')}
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
              type="button"
              className="stop"
              onClick={() => cancel(run)}
              title="Остановить (Esc)"
              aria-label="Остановить генерацию"
            >
              <Square fill="currentColor" />
            </button>
          )}
          <button
            type="button"
            className="send"
            title={run || pending ? 'В очередь (Enter)' : 'Отправить (Enter)'}
            aria-label={run || pending ? 'Поставить сообщение в очередь' : 'Отправить сообщение'}
            onClick={send}
            disabled={disabled || (!draft.trim() && !files.length) || active}
          >
            <ArrowUp />
          </button>
        </div>
      </div>
      {drop && (
        <div className="drop-overlay" role="status">
          <div className="drop-card">
            <ImagePlus aria-hidden />
            <span>Отпустите изображения, чтобы прикрепить</span>
          </div>
        </div>
      )}
    </div>
  )
}
