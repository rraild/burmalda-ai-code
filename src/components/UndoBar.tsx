import { Undo2 } from 'lucide-react'
import { GlassButton } from './liquid-glass/glass-button'
import { blank, useChat } from '../stores/chatStore'
import { filesWord } from '../lib/undo'

export function UndoBar({ id }: { id: string }) {
  const chat = useChat((s) => s.chats[id] ?? blank)
  if (chat.run || chat.pending) return null
  const info = chat.undo
  const files = info?.files ?? []
  if (!info?.runId || !files.length) return null
  const conflicts = files.filter((file) => file.conflict)
  const list = files.map((file) => file.path).join(', ')
  const description =
    `Отменить изменения последнего хода: ${files.length} ${filesWord(files.length)} — ${list}` +
    (conflicts.length
      ? `. Файлы, изменённые после ответа, будут пропущены: ${conflicts
          .map((file) => file.path)
          .join(', ')}`
      : '')
  return (
    <div className="undo-bar">
      <GlassButton
        size="md"
        material="clear"
        tempo="quick"
        className="undo-trigger"
        disabled={!!chat.undoBusy}
        aria-busy={chat.undoBusy || undefined}
        aria-label={description}
        title={description}
        icon={<Undo2 aria-hidden />}
        iconPosition="start"
        onClick={() => void useChat.getState().undoLast(id)}
      >
        {chat.undoBusy ? 'Отменяю…' : `Отменить изменения · ${files.length}`}
      </GlassButton>
      <span className="undo-files" title={list}>
        {files.map((file, index) => (
          <span key={file.path}>
            {index > 0 ? ', ' : ''}
            {file.path}
            {file.conflict ? ' (изменён после ответа)' : ''}
          </span>
        ))}
      </span>
    </div>
  )
}
