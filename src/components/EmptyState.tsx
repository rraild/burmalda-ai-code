import { modifier } from '../lib/platform'
import {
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
  const { workspace, loading, id, create } = useSessions()
  const { accounts, login } = useAccounts()
  const open = useSettings((s) => s.open)
  if (loading)
    return (
      <div className="empty">
        <LoaderCircle className="animate-spin" />
      </div>
    )
  const connected = accounts.some((a) => a.enabled && a.status === 'ok')
  if (!id && workspace)
    return (
      <div className="empty">
        <h1>Не удалось открыть чат</h1>
        <button className="primary" onClick={create}>
          Создать чат
        </button>
      </div>
    )
  if (!connected && id) {
    const limited = accounts.some((a) => a.enabled && a.status === 'limited')
    return (
      <div className="empty">
        <img width="64" src="/brand.svg" alt="" />
        <h1>
          {!accounts.length
            ? 'Подключите ChatGPT'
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
  if (!workspace)
    return (
      <div className="empty">
        <img className="project-art" src="/project.svg" alt="" />
        <h1>Чат с кодом</h1>
        <p>
          Вставьте код или откройте папку <kbd>{modifier} O</kbd>
        </p>
      </div>
    )
  return (
    <div className="empty">
      <img className="project-art" src="/project.svg" alt="" />
      {workspace.isDefault ? (
        <>
          <h1>Папка по умолчанию</h1>
          <p>
            Burmalda AI Code · файлы и команды доступны. Чтобы работать с проектом, откройте его
            папку <kbd>{modifier} O</kbd>
          </p>
        </>
      ) : (
        <h1>{workspace.name}</h1>
      )}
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
