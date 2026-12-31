import { useState } from 'react'
import {
  PanelLeft,
  SquarePen,
  MessageSquare,
  ShieldQuestion,
  Ellipsis,
  Pencil,
  Trash2,
  LoaderCircle,
  Settings2,
  UserRound,
  Check,
  X,
} from 'lucide-react'
import { WorkspacePicker } from './WorkspacePicker'
import { useSessions } from '../stores/sessionStore'
import { useSettings } from '../stores/settingsStore'
import { useAccounts } from '../stores/accountStore'
import { useChat } from '../stores/chatStore'
import type { Session } from '../lib/types'

function Row({ row }: { row: Session }) {
  const { id, activate, remove, rename, workspaces } = useSessions(),
    folder = workspaces.find((w) => w.id === row.workspaceId),
    run = useChat((s) => s.chats[row.id]?.run),
    waiting = useChat((s) => !!s.chats[row.id]?.approval)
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
            title={row.title + ' · ' + (folder?.path ?? 'Без папки')}
            onClick={() => activate(row.id)}
            onContextMenu={(e) => {
              e.preventDefault()
              set('menu')
            }}
          >
            {waiting ? (
              <ShieldQuestion className="warm" />
            ) : run ? (
              <LoaderCircle className="animate-spin" />
            ) : (
              <MessageSquare />
            )}
            <span className="truncate">
              {row.title}
              {waiting ? (
                <small className="block truncate warm">Нужно разрешение</small>
              ) : folder && (
                <small className="block truncate text-[var(--muted)]">{folder.name}</small>
              )}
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
export function Sidebar({ hide }: { hide: () => void }) {
  const { sessions, create } = useSessions(),
    { accounts, login } = useAccounts(),
    open = useSettings((s) => s.open)
  const active = accounts.find((a) => a.enabled && a.status === 'ok')
  return (
    <aside>
      <div className="brand">
        <img src="/brand.svg" alt="" width={28} />
        Burmalda <span>AI Code</span>
        <button className="icon ml-auto" title="Свернуть панель" onClick={hide}>
          <PanelLeft />
        </button>
      </div>
      <WorkspacePicker />
      <button className="new" onClick={create}>
        <SquarePen />
        Новый чат<kbd>Ctrl + N</kbd>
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
        <button className="row" onClick={() => open('general')}>
          <Settings2 />
          Настройки<kbd>Ctrl + ,</kbd>
        </button>
        <button
          className="row profile"
          onClick={() => (accounts.length ? open('accounts') : login())}
        >
          <span className="avatar">{active ? active.email[0].toUpperCase() : <UserRound />}</span>
          <span className="truncate">
            {active?.email ?? (accounts.length ? 'Аккаунты' : 'Войти в ChatGPT')}
          </span>
        </button>
      </footer>
    </aside>
  )
}
