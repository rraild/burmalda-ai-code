import { useEffect, useRef, useState } from 'react'
import { modifier } from '../lib/platform'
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
  Search,
  Copy,
} from 'lucide-react'
import { useSessions } from '../stores/sessionStore'
import { useSettings } from '../stores/settingsStore'
import { useChat } from '../stores/chatStore'
import type { Session, SessionSearchResult } from '../lib/types'
import { LimitsControl } from './LimitRing'
import { GlassInput } from './liquid-glass/glass-input'

function Row({ row, snippet }: { row: Session; snippet?: string | null }) {
  const { id, activate, remove, rename, fork, workspaces } = useSessions(),
    folder =
      workspaces.find((w) => w.id === row.workspaceId) ?? workspaces.find((w) => w.isDefault),
    run = useChat((s) => s.chats[row.id]?.run),
    waiting = useChat((s) => !!s.chats[row.id]?.approval || !!s.chats[row.id]?.question),
    asking = useChat((s) => !s.chats[row.id]?.approval && !!s.chats[row.id]?.question)
  const [mode, set] = useState(''),
    [text, change] = useState(row.title)
  const root = useRef<HTMLDivElement>(null)
  const close = () => set('')
  // The action menu closes on a click outside the row. Focus loss alone (for
  // example, when the clicked "more" button is replaced by the menu) must not
  // close it.
  useEffect(() => {
    if (mode !== 'menu') return
    const away = (e: PointerEvent) => {
      if (!(e.target instanceof Node) || !root.current?.contains(e.target)) set('')
    }
    document.addEventListener('pointerdown', away)
    return () => document.removeEventListener('pointerdown', away)
  }, [mode])
  return (
    <div
      ref={root}
      className={
        'session ' +
        (row.id === id ? 'selected ' : '') +
        (mode ? 'mode-' + mode : '')
      }
      data-session-id={row.id}
      onKeyDown={(e) => {
        if (mode && e.key === 'Escape') {
          e.stopPropagation()
          close()
        }
      }}
      onBlur={(e) => {
        if (e.relatedTarget && !e.currentTarget.contains(e.relatedTarget) && mode === 'menu')
          close()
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
            className="icon"
            title="Переименовать чат"
            aria-label="Переименовать чат"
            autoFocus
            onClick={() => {
              change(row.title)
              set('edit')
            }}
          >
            <Pencil />
          </button>
          <button
            className="icon"
            disabled={!!run}
            title={run ? 'Дождитесь окончания ответа' : 'Создать копию чата'}
            aria-label="Создать копию чата"
            onClick={() => {
              close()
              void fork(row.id)
            }}
          >
            <Copy />
          </button>
          <button
            className="icon ml-auto failed"
            disabled={!!run}
            onClick={() => set('delete')}
            title="Удалить чат"
            aria-label="Удалить чат"
          >
            <Trash2 />
          </button>
          <button className="icon" onClick={close} title="Закрыть" aria-label="Закрыть">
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
              {snippet ? (
                <small className="session-snippet block truncate">{snippet}</small>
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
  const { sessions, create, query, results, searching, searchError, setQuery } = useSessions(),
    open = useSettings((s) => s.open)
  const trimmed = query.trim()
  useEffect(() => {
    if (!trimmed) return
    const timer = setTimeout(() => {
      void useSessions.getState().search(trimmed)
    }, 180)
    return () => clearTimeout(timer)
  }, [trimmed])
  const needle = trimmed.toLowerCase()
  const titleMatches = needle
    ? sessions.filter((row) => row.title.toLowerCase().includes(needle))
    : sessions
  const merged = new Map<string, SessionSearchResult>()
  for (const row of titleMatches) merged.set(row.id, { ...row, snippet: null })
  if (needle) {
    for (const row of results) {
      const prev = merged.get(row.id)
      merged.set(row.id, prev ? { ...prev, snippet: row.snippet } : row)
    }
  }
  const visible: (Session & { snippet?: string | null })[] = needle
    ? [...merged.values()].sort((a, b) => b.updatedAt - a.updatedAt)
    : sessions
  return (
    <aside>
      <button className="new" onClick={create}>
        <SquarePen />
        Новый чат<kbd>{modifier} N</kbd>
      </button>
      <div className="session-search">
        <GlassInput
          id="session-search"
          size="md"
          value={query}
          onValueChange={(next) => setQuery(next)}
          start={<Search aria-hidden />}
          end={query ? undefined : <kbd>{modifier} K</kbd>}
          placeholder="Поиск чатов"
          aria-label="Поиск чатов"
          clearLabel="Очистить поиск"
          material="clear"
          className="w-full"
          onKeyDown={(e) => {
            if (e.key === 'Escape') {
              e.preventDefault()
              e.stopPropagation()
              if (query) setQuery('')
              else e.currentTarget.blur()
            }
          }}
        />
      </div>
      <h3>Чаты</h3>
      <div className="history" aria-busy={searching || undefined}>
        {visible.length ? (
          visible.map((row) => <Row key={row.id} row={row} snippet={row.snippet} />)
        ) : needle ? (
          <div className="no-history" role="status">
            {searching ? (
              <>
                <LoaderCircle className="animate-spin" />
                Поиск…
              </>
            ) : searchError ? (
              'Не удалось выполнить поиск'
            ) : (
              <>
                <Search />
                Ничего не найдено
              </>
            )}
          </div>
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
          Настройки<kbd>{modifier} ,</kbd>
        </button>
      </footer>
    </aside>
  )
}
