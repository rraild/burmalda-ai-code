import { PanelLeft, Square, FolderPlus } from 'lucide-react'
import { EmptyState } from './EmptyState'
import { AccountPill } from './AccountsTab'
import { useAccounts } from '../stores/accountStore'
import { useSessions } from '../stores/sessionStore'
import { useSettings } from '../stores/settingsStore'
import { cancel, useChat } from '../stores/chatStore'
import { Composer } from './Composer'
import { MessageList } from './MessageList'
import { ModelPicker } from './ModelPicker'

export function ChatView({ collapsed, show }: { collapsed: boolean; show: () => void }) {
  const { workspace, pick, id, model, select, sessions, loading } = useSessions(),
    models = useSettings((s) => s.models)
  const { accounts } = useAccounts(),
    account = accounts.find((a) => a.enabled && a.status === 'ok')
  const run = useChat((s) => s.chats[id]?.run),
    title = sessions.find((s) => s.id === id)?.title ?? 'Новый чат'
  return (
    <main>
      <header>
        {collapsed && (
          <button className="icon" title="Показать панель" onClick={show}>
            <PanelLeft />
          </button>
        )}
        <div className="min-w-0 mr-auto">
          <div className="truncate">{title}</div>
          {workspace && (
            <div className="path truncate" title={workspace.path}>
              {workspace.path}
            </div>
          )}
        </div>
        {!workspace && (
          <button onClick={pick} title="Выбрать папку (Ctrl+O)">
            <FolderPlus />
            <span className="hidden lg:inline">Выбрать папку</span>
          </button>
        )}
        {run && (
          <button className="failed" onClick={() => cancel(run)}>
            <Square />
            Стоп
          </button>
        )}
        <ModelPicker {...{ model, models, select }} />
        <AccountPill />
      </header>
      <MessageList id={id}>
        <EmptyState />
      </MessageList>
      <Composer {...{ id, model, models, select }} disabled={loading || !id || !account} />
    </main>
  )
}
