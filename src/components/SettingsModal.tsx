import { useEffect, useRef } from 'react'
import { Settings2, Users, X, Mic, Plug } from 'lucide-react'
import { useSettings } from '../stores/settingsStore'
import { McpTab } from './McpTab'
import { AccessPicker } from './AccessPicker'
import { AccountsTab } from './AccountsTab'
import { UpdateSettings } from './UpdateDialog'
import { ModelPicker, EffortPicker } from './ModelPicker'
import { useChat } from '../stores/chatStore'
import type { Settings } from '../lib/types'

function General() {
  const { value, save, models } = useSettings()
  return (
    <>
      <h2>Общее</h2>
      <label>
        Тема
        <select
          value={value.theme}
          onChange={(e) => save({ theme: e.target.value as Settings['theme'] })}
        >
          <option value="dark">Тёмная</option>
          <option value="light">Светлая</option>
          <option value="system">Системная</option>
        </select>
      </label>
      <div className="setting">
        Модель новых чатов
        <ModelPicker models={models} model={value.model} select={(model) => save({ model })} />
      </div>
      <div className="setting">
        Мощность рассуждений
        <EffortPicker
          model={value.model}
          value={value.effort}
          select={(effort) => save({ effort })}
        />
      </div>
      <div className="setting">
        Доступ в новых чатах
        <AccessPicker defaults value={value.access} select={(access) => save({ access })} />
      </div>
      <label>
        Показывать окно браузера
        <input
          type="checkbox"
          role="switch"
          checked={!!value.showBrowser}
          onChange={(e) => save({ showBrowser: e.target.checked })}
        />
      </label>
      <p>
        Команды запускаются с вашими правами. Они могут изменять файлы за пределами проекта и
        обращаться к сети. Агент открывает сайты в Chrome или Edge; окно браузера можно показывать
        или скрывать. В режиме «Спрашивать разрешение» новые домены и скачивание файлов
        подтверждаются, а браузер закрывается после ответа.
      </p>
      <UpdateSettings />
    </>
  )
}
function VoiceSettings() {
  const { value, save } = useSettings()
  return (
    <>
      <h2>Диктовка</h2>
      <p>
        TinyASR распознаёт речь на этом устройстве. При первом запуске загрузятся модели с Hugging
        Face (около 40 МБ). Аудиозапись остаётся в оперативной памяти.
      </p>
      <label>
        {value.voiceAuto ? 'Запасной язык' : 'Язык речи'}
        <select
          value={value.voiceLanguage}
          onChange={(e) => save({ voiceLanguage: e.target.value as Settings['voiceLanguage'] })}
        >
          <option value="ru">Русский</option>
          <option value="en">English</option>
          <option value="uk">Українська</option>
        </select>
      </label>
      <label>
        Определять язык автоматически
        <input
          type="checkbox"
          role="switch"
          checked={value.voiceAuto}
          onChange={(e) => save({ voiceAuto: e.target.checked })}
        />
      </label>
      <label>
        Разбивать текст на абзацы
        <input
          type="checkbox"
          role="switch"
          checked={value.voiceParagraphs}
          onChange={(e) => save({ voiceParagraphs: e.target.checked })}
        />
      </label>
      <label>
        Отправлять после диктовки
        <input
          type="checkbox"
          role="switch"
          checked={value.voiceSend}
          onChange={(e) => save({ voiceSend: e.target.checked })}
        />
      </label>
      <p>
        Нажмите микрофон, затем галочку для завершения. Esc отменяет запись.{' '}
        {value.voiceSend
          ? 'Весь черновик будет отправлен в ChatGPT сразу.'
          : 'Текст добавится в конец черновика.'}
      </p>
    </>
  )
}
export function SettingsModal() {
  const notice = useChat((s) => s.notice)
  const { tab, open } = useSettings(),
    ref = useRef<HTMLDialogElement>(null)
  useEffect(() => {
    const modal = ref.current!
    modal.showModal()
    return () => modal.close()
  }, [])
  return (
    <dialog
      ref={ref}
      aria-label="Настройки"
      onMouseDown={(e) => {
        if (e.target === ref.current) open()
      }}
      onCancel={(e) => {
        e.preventDefault()
        open()
      }}
    >
      <div className="settings">
        <nav>
          <h3>Настройки</h3>
          <button
            className={'row ' + (tab === 'general' ? 'selected' : '')}
            onClick={() => open('general')}
          >
            <Settings2 />
            Общее
          </button>
          <button
            className={'row ' + (tab === 'accounts' ? 'selected' : '')}
            onClick={() => open('accounts')}
          >
            <Users />
            Аккаунты
          </button>
          <button
            className={'row ' + (tab === 'voice' ? 'selected' : '')}
            onClick={() => open('voice')}
          >
            <Mic />
            Диктовка
          </button>
          <button
            className={'row ' + (tab === 'mcp' ? 'selected' : '')}
            onClick={() => open('mcp')}
          >
            <Plug />
            MCP
          </button>
        </nav>
        <section>
          {tab === 'general' && <General />}
          {tab === 'voice' && <VoiceSettings />}
          {tab === 'accounts' && <AccountsTab />}
          {tab === 'mcp' && <McpTab />}
        </section>
        <button className="icon close" title="Закрыть (Esc)" onClick={() => open()}>
          <X />
        </button>
        {notice && (
          <div className="toast" role="status">
            {notice}
          </div>
        )}
      </div>
    </dialog>
  )
}
