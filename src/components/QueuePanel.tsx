import { useEffect, useRef, useState } from 'react'
import { Check, Clock, Pencil, Send, Trash2, X } from 'lucide-react'
import { blank, useChat } from '../stores/chatStore'
import { AttachmentThumb } from './AttachmentThumb'
import { partImageAttachment } from '../lib/attachments'
import type { ImagePart, Message } from '../lib/types'

const textOf = (m: Message) => m.parts.map((p) => (p.type === 'text' ? p.text : '')).join('')
const imagesOf = (m: Message) => m.parts.filter((p): p is ImagePart => p.type === 'image')

export function QueuePanel({ id, disabled }: { id: string; disabled: boolean }) {
  const queue = useChat((s) => (s.chats[id] ?? blank).queue).filter((m) => !m.delivering)
  const run = useChat((s) => (s.chats[id] ?? blank).run)
  const [editing, setEditing] = useState<string | null>(null)
  const [value, setValue] = useState('')
  const [active, setActive] = useState<string | null>(null)
  const editRef = useRef<HTMLTextAreaElement>(null)
  useEffect(() => {
    setEditing(null)
    setValue('')
    setActive(null)
  }, [id])
  useEffect(() => {
    if (!editing) return
    const box = editRef.current
    if (!box) return
    box.focus()
    box.setSelectionRange(box.value.length, box.value.length)
  }, [editing])
  if (!queue.length) return null
  const focusEdit = (messageId: string) =>
    requestAnimationFrame(() =>
      document.querySelector<HTMLButtonElement>(`[data-queue-edit="${messageId}"]`)?.focus(),
    )
  const startEdit = (m: Message) => {
    setEditing(m.id)
    setValue(textOf(m))
  }
  const cancelEdit = () => {
    if (editing) focusEdit(editing)
    setEditing(null)
    setValue('')
  }
  const saveEdit = async (messageId: string) => {
    const text = value.trim()
    if (!text) return
    if (await useChat.getState().queueEdit(id, messageId, text)) {
      setEditing(null)
      setValue('')
      focusEdit(messageId)
    }
  }
  const runAction = async (messageId: string, action: 'send' | 'delete') => {
    setActive(messageId)
    try {
      const chat = useChat.getState()
      if (action === 'send') await chat.queueSend(id, messageId)
      else {
        await chat.queueDelete(id, messageId)
        focusEdit(messageId)
      }
    } finally {
      setActive(null)
    }
  }
  return (
    <section className="queue" aria-label="Очередь сообщений">
      <div className="queue-head">
        <Clock aria-hidden />
        <span className="queue-count" role="status">
          {queue.length} в очереди
        </span>
      </div>
      <ol className="queue-list">
        {queue.map((m) => {
          if (editing === m.id)
            return (
              <li key={m.id} className="queue-item" data-queue-id={m.id}>
                <div className="queue-edit">
                  <textarea
                    ref={editRef}
                    rows={2}
                    value={value}
                    aria-label="Редактировать сообщение в очереди"
                    placeholder={
                      !textOf(m) && imagesOf(m).length ? 'Добавьте подпись к изображению…' : undefined
                    }
                    onChange={(e) => setValue(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === 'Escape') {
                        e.preventDefault()
                        e.stopPropagation()
                        cancelEdit()
                      } else if (
                        e.key === 'Enter' &&
                        !e.shiftKey &&
                        !e.nativeEvent.isComposing
                      ) {
                        e.preventDefault()
                        e.stopPropagation()
                        void saveEdit(m.id)
                      }
                    }}
                  />
                  <div className="queue-actions">
                    <button
                      className="queue-btn accent"
                      onClick={() => void saveEdit(m.id)}
                      disabled={!value.trim()}
                    >
                      <Check aria-hidden /> Сохранить
                    </button>
                    <button className="queue-btn" onClick={cancelEdit}>
                      <X aria-hidden /> Отмена
                    </button>
                  </div>
                </div>
              </li>
            )
          return (
            <li key={m.id} className="queue-item" data-queue-id={m.id}>
              <div className="queue-body">
                <span className="queue-badge">В очереди</span>
                {textOf(m) && <p className="queue-text">{textOf(m)}</p>}
                {imagesOf(m).length > 0 && (
                  <div className="queue-images">
                    {imagesOf(m).map((p) => (
                      <AttachmentThumb
                        key={p.attachmentId}
                        att={partImageAttachment(p)}
                        variant="queued-image"
                      />
                    ))}
                  </div>
                )}
              </div>
              <div className="queue-actions">
                <button
                  className="queue-btn accent"
                  onClick={() => void runAction(m.id, 'send')}
                  disabled={disabled || !!run || active === m.id}
                  title={run ? 'Дождитесь окончания текущего ответа' : 'Отправить сейчас'}
                >
                  <Send aria-hidden /> Отправить
                </button>
                <button
                  className="queue-btn"
                  data-queue-edit={m.id}
                  onClick={() => startEdit(m)}
                  disabled={disabled || active === m.id}
                >
                  <Pencil aria-hidden /> Редактировать
                </button>
                <button
                  className="queue-btn danger"
                  onClick={() => void runAction(m.id, 'delete')}
                  disabled={disabled || active === m.id}
                >
                  <Trash2 aria-hidden /> Удалить
                </button>
              </div>
            </li>
          )
        })}
      </ol>
    </section>
  )
}
