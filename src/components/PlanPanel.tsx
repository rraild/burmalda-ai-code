import { useState } from 'react'
import { Check, ChevronDown, Circle, CircleSlash, ListTodo, LoaderCircle } from 'lucide-react'
import { useChat } from '../stores/chatStore'
import type { Todo } from '../lib/types'

const statusLabel: Record<Todo['status'], string> = {
  pending: 'Ожидает',
  in_progress: 'В работе',
  completed: 'Выполнено',
  cancelled: 'Отменено',
}
const priorityLabel: Record<Todo['priority'], string> = {
  high: 'Высокий приоритет',
  medium: 'Средний приоритет',
  low: 'Низкий приоритет',
}
const priorityShort: Record<Todo['priority'], string> = {
  high: 'высокий',
  medium: 'средний',
  low: 'низкий',
}

function StatusIcon({ status }: { status: Todo['status'] }) {
  if (status === 'completed') return <Check aria-hidden />
  if (status === 'in_progress') return <LoaderCircle className="plan-spin" aria-hidden />
  if (status === 'cancelled') return <CircleSlash aria-hidden />
  return <Circle aria-hidden />
}

// The plan is per-chat and replaced as a whole by the todowrite tool. It lives
// above the queue so it stays visible while the agent works and the user types.
export function PlanPanel({ id }: { id: string }) {
  const todos = useChat((s) => s.chats[id]?.todos)
  const [collapsed, setCollapsed] = useState(false)
  if (!todos?.length) return null
  const total = todos.length
  const done = todos.filter((todo) => todo.status === 'completed').length
  const active = todos.filter((todo) => todo.status === 'in_progress').length
  const percent = Math.round((done / total) * 100)
  const listId = `plan-list-${id}`
  return (
    <section className={'plan' + (collapsed ? ' collapsed' : '')} aria-label="План выполнения">
      <div className="plan-head">
        <button
          type="button"
          className="plan-toggle"
          aria-expanded={!collapsed}
          aria-controls={listId}
          onClick={() => setCollapsed((value) => !value)}
        >
          <ListTodo aria-hidden />
          <span className="plan-title">План</span>
          <span className="plan-count">
            {done} из {total}
          </span>
          {active > 0 && <span className="plan-active">{active} в работе</span>}
          <ChevronDown className="plan-chevron" aria-hidden />
        </button>
        <span
          className="plan-meter"
          role="progressbar"
          aria-label="Выполнено задач"
          aria-valuemin={0}
          aria-valuemax={total}
          aria-valuenow={done}
          aria-valuetext={`${done} из ${total}`}
        >
          <span style={{ width: `${percent}%` }} />
        </span>
      </div>
      {!collapsed && (
        <ol className="plan-list" id={listId}>
          {todos.map((todo) => (
            <li key={todo.id} className={`plan-item ${todo.status}`}>
              <span
                className="plan-status"
                role="img"
                aria-label={statusLabel[todo.status]}
                title={statusLabel[todo.status]}
              >
                <StatusIcon status={todo.status} />
              </span>
              <span className="plan-content">{todo.content}</span>
              <span
                className={`plan-priority ${todo.priority}`}
                title={priorityLabel[todo.priority]}
              >
                {priorityShort[todo.priority]}
              </span>
            </li>
          ))}
        </ol>
      )}
    </section>
  )
}
