import { PanelLeft, Square, ShieldQuestion, MessageCircleQuestion, ArrowRight } from 'lucide-react'
import { EmptyState } from './EmptyState'
import { AccountPill } from './AccountsTab'
import { useAccounts } from '../stores/accountStore'
import { useSessions } from '../stores/sessionStore'
import { useSettings } from '../stores/settingsStore'
import { cancel, useChat } from '../stores/chatStore'
import { Composer } from './Composer'
import { MessageList } from './MessageList'
import { GitButton } from './GitPanel'
import { WorkspacePicker } from './WorkspacePicker'

function PendingApproval() {
  const { id, sessions, activate } = useSessions()
  const waiting = useChat((s) =>
    sessions.find((row) => row.id !== id && (s.chats[row.id]?.approval || s.chats[row.id]?.question)),
  )
  const asking = useChat((s) =>
    waiting ? !s.chats[waiting.id]?.approval && !!s.chats[waiting.id]?.question : false,
  )
  if (!waiting) return null
  return (
    <div role="status" className="flex justify-center px-4 pt-2">
      <button className="max-w-full bg-[var(--tint)]" onClick={() => activate(waiting.id)}>
        {asking ? <MessageCircleQuestion className="warm" /> : <ShieldQuestion className="warm" />}
        <span className="truncate">
          {asking ? 'Нужен ответ' : 'Нужно разрешение'}: {waiting.title}
        </span>
        <ArrowRight />
      </button>
    </div>
  )
}

export function Header({ open, toggle }: { open: boolean; toggle: () => void }) {
  const { id, sessions } = useSessions()
  const run = useChat((s) => s.chats[id]?.run)
  const title = sessions.find((s) => s.id === id)?.title ?? 'Новый чат'
  return (
    <header>
      <div className="brand">
        <button
          className="icon"
          aria-expanded={open}
          title={open ? 'Свернуть панель' : 'Показать панель'}
          onClick={toggle}
        >
          <PanelLeft />
        </button>
        <img src="/brand.svg" alt="" width="32" height="32" />
        <span>
          Burmalda <span>AI Code</span>
        </span>
      </div>
      <div className="location">
        <WorkspacePicker />
        <GitButton />
        <span className="chat-title truncate" title={title}>
          {title}
        </span>
      </div>
      <div className="header-actions">
        {run && (
          <button className="failed" onClick={() => cancel(run)} title="Остановить (Esc)">
            <Square /> Стоп
          </button>
        )}
        <AccountPill />
      </div>
    </header>
  )
}

export function ChatView() {
  const { id, model, select, loading } = useSessions(),
    models = useSettings((s) => s.models)
  const { accounts } = useAccounts(),
    account = accounts.find((a) => a.enabled && a.status === 'ok')
  return (
    <main>
      <PendingApproval />
      <MessageList id={id}>
        <EmptyState />
      </MessageList>
      <Composer {...{ id, model, models, select }} disabled={loading || !id || !account} />
    </main>
  )
}
