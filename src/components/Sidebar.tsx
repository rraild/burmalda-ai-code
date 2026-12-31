import { useState } from 'react'
import {
  SquarePen,
  MessageSquare,
  ShieldQuestion,
  MessageCircleQuestion,
  Ellipsis,
  Pencil,
  Trash2,
  LoaderCircle,
  Settings2,
  Check,
  X,
} from 'lucide-react'
import { useSessions } from '../stores/sessionStore'
import { useSettings } from '../stores/settingsStore'
import { useChat } from '../stores/chatStore'
import type { Session } from '../lib/types'
import { LimitsControl } from './LimitRing'

function Row({ row }: { row: Session }) {
  const { id, activate, remove, rename, workspaces } = useSessions(),
    folder =
      workspaces.find((w) => w.id === row.workspaceId) ?? workspaces.find((w) => w.isDefault),
    run = useChat((s) => s.chats[row.id]?.run),
    waiting = useChat((s) => !!s.chats[row.id]?.approval || !!s.chats[row.id]?.question),
    asking = useChat((s) => !s.chats[row.id]?.approval && !!s.chats[row.id]?.question)
  const [mode, set] = useState(''),
    [text, change] = useState(row.title)
  const close = () => set('')
  return (
    <div
      className={'session ' + (row.id === id ? 'selected' : '')}
      onKeyDown={(e) => {
        if (mode && e.key === 'Escape') {
          e.stopPropagation()
          close()
        }
      }}
      onBlur={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget) && mode === 'menu') close()
      }}
    >
      {mode === 'edit' ? (
        <form
          onSubmit={(e) => {
            e.preventDefault()
            if (text.trim()) {
              void rename(row.id, text)
              close()
            }
          }}
        >
          <input
            aria-label="Название чата"
            value={text}
            maxLength={140}
            onChange={(e) => change(e.target.value)}
            autoFocus
            onFocus={(e) => e.target.select()}
          />
          <button className="icon" title="Сохранить">
            <Check />
          </button>
          <button className="icon" type="button" title="Отмена" onClick={close}>
            <X />
          </button>
        </form>
      ) : mode === 'delete' ? (
        <>
          <span className="pl-3 text-xs">Удалить чат?</span>
          <button className="icon ml-auto failed" onClick={() => remove(row.id)} title="Удалить">
            <Trash2 />
          </button>
          <button className="icon" onClick={close} title="Отмена">
            <X />
          </button>
        </>
      ) : mode === 'menu' ? (
        <>
          <button
            onClick={() => {
              change(row.title)
              set('edit')
            }}
          >
            <Pencil />
            Переименовать
          </button>
          <button
            className="icon ml-auto failed"
            disabled={!!run}
            onClick={() => set('delete')}
            title="Удалить чат"
          >
            <Trash2 />
          </button>
          <button className="icon" onClick={close} title="Закрыть">
            <X />
          </button>
        </>
      ) : (
        <>
          <button
            className="row min-w-0"
            aria-current={row.id === id ? 'page' : undefined}
            title={row.title + ' · ' + (folder?.path ?? 'Папка по умолчанию')}
            onClick={() => activate(row.id)}
            onContextMenu={(e) => {
              e.preventDefault()
              set('menu')
            }}
          >
            {asking ? (
              <MessageCircleQuestion className="warm" />
            ) : waiting ? (
              <ShieldQuestion className="warm" />
            ) : run ? (
              <LoaderCircle className="animate-spin" />
            ) : (
              <MessageSquare />
            )}
            <span className="truncate">
              {row.title}
              {waiting ? (
                <small className="block truncate warm">
                  {asking ? 'Нужен ответ' : 'Нужно разрешение'}
                </small>
              ) : null}
            </span>
          </button>
          <button className="icon more" title="Действия с чатом" onClick={() => set('menu')}>
            <Ellipsis />
          </button>
        </>
      )}
    </div>
  )
}
export function Sidebar() {
  const { sessions, create } = useSessions(),
    open = useSettings((s) => s.open)
  return (
    <aside>
      <button className="new" onClick={create}>
        <SquarePen />
        Новый чат<kbd>Ctrl N</kbd>
      </button>
      <h3>Чаты</h3>
      <div className="history">
        {sessions.length ? (
          sessions.map((row) => <Row key={row.id} row={row} />)
        ) : (
          <div className="no-history">
            <MessageSquare />
            Здесь появятся ваши чаты
          </div>
        )}
      </div>
      <footer>
        <LimitsControl />
        <button className="row" onClick={() => open('general')}>
          <Settings2 />
          Настройки<kbd>Ctrl ,</kbd>
        </button>
      </footer>
    </aside>
  )
}
