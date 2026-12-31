import {
  FolderOpen,
  ArrowRight,
  LogIn,
  Users,
  LoaderCircle,
  CodeXml,
  TestTubeDiagonal,
  Network,
} from 'lucide-react'
import { useAccounts } from '../stores/accountStore'
import { useSessions } from '../stores/sessionStore'
import { useSettings } from '../stores/settingsStore'
import { useChat } from '../stores/chatStore'

const starters = [
  {
    icon: Network,
    title: 'Структура проекта',
    text: 'Изучи структуру проекта и объясни, где находятся основные модули и как они связаны.',
  },
  {
    icon: CodeXml,
    title: 'Ревью кода',
    text: 'Проведи ревью последних изменений. Покажи возможные проблемы с указанием файлов и строк.',
  },
  {
    icon: TestTubeDiagonal,
    title: 'Тесты',
    text: 'Изучи, как устроены тесты в проекте. Предложи, какие сценарии стоит покрыть в первую очередь.',
  },
]

export function EmptyState() {
  const { workspace, pick, loading, id, create } = useSessions()
  const { accounts, login } = useAccounts()
  const open = useSettings((s) => s.open)
  if (loading)
    return (
      <div className="empty">
        <LoaderCircle className="animate-spin" />
      </div>
    )
  if (!workspace && (accounts.some((a) => a.enabled && a.status === 'ok') || !id))
    return (
      <div className="empty">
        <img className="project-art" src="/project.svg" alt="" />
        <h1>С чего начнём?</h1>
        <p>
          Задайте вопрос или вставьте код в чат.
          <br />
          Для работы с файлами и командами выберите папку.
        </p>
        <button className="primary" onClick={pick} title="Открыть папку (Ctrl+O)">
          <FolderOpen />
          Выбрать папку
        </button>
      </div>
    )
  if (!id)
    return (
      <div className="empty">
        <h1>Не удалось открыть чат</h1>
        <button className="primary" onClick={create}>
          Создать чат
        </button>
      </div>
    )
  if (!accounts.some((a) => a.enabled && a.status === 'ok')) {
    const limited = accounts.some((a) => a.enabled && a.status === 'limited')
    return (
      <div className="empty">
        <div className="welcome-mark" aria-hidden="true">
          <img width="58" src="/brand.svg" alt="" />
        </div>
        <h1>
          {!accounts.length
            ? 'Войдите в ChatGPT'
            : limited
              ? 'Достигнут лимит ChatGPT'
              : 'Нет доступных аккаунтов'}
        </h1>
        <p>
          {!accounts.length
            ? 'Используйте аккаунт с доступом к Codex. Страница входа откроется в браузере.'
            : limited
              ? 'Проверьте время сброса или добавьте аккаунт.'
              : 'Включите аккаунт или повторите вход в настройках.'}
        </p>
        {accounts.length ? (
          <button className="primary" onClick={() => open('accounts')}>
            <Users />
            Управление аккаунтами
          </button>
        ) : (
          <button className="primary" onClick={() => login()}>
            <LogIn />
            Войти в ChatGPT
          </button>
        )}
      </div>
    )
  }
  return (
    <div className="empty">
      <img src="/brand.svg" alt="" width="46" />
      <h1>С чего начнём?</h1>
      <div className="starters">
        {starters.map(({ icon: Icon, title, text }) => (
          <button
            key={title}
            onClick={() => {
              const chat = useChat.getState(),
                draft = chat.chats[id]?.draft
              chat.patch(id, { draft: draft ? draft + '\n' + text : text })
              document.querySelector('textarea')?.focus()
            }}
          >
            <Icon />
            {title}
            <ArrowRight />
          </button>
        ))}
      </div>
    </div>
  )
}
