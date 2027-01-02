import { useEffect, useRef, useState, type ReactNode } from 'react'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { ArrowLeft, ArrowRight, Copy, Info, Minus, PanelLeft, Square, X } from 'lucide-react'
import {
  Menu, MenuCheckboxItem, MenuContent, MenuItem, MenuItemIndicator, MenuSeparator,
  MenuShortcut, MenuTrigger,
} from '@ui-sdk/react/menu'
import { call, desktop } from '../lib/ipc'
import { macOS, modifier } from '../lib/platform'
import { useSessions } from '../stores/sessionStore'
import { useSettings } from '../stores/settingsStore'
import { useUpdates } from '../stores/updateStore'
import { useGit } from '../stores/gitStore'
import { notify } from '../stores/chatStore'
import './titlebar.css'

const appWindow = desktop ? getCurrentWindow() : null
const close = () => void appWindow?.close().catch(notify)
const maximize = () => void appWindow?.toggleMaximize().catch(notify)

function WindowControls() {
  const [maximized, setMaximized] = useState(false)
  useEffect(() => {
    if (!appWindow) return
    const sync = () => void appWindow?.isMaximized().then(setMaximized).catch(notify)
    sync()
    const off = appWindow.onResized(sync)
    return () => { void off.then((stop) => stop()).catch(notify) }
  }, [])
  const label = maximized ? 'Восстановить' : 'Развернуть'
  return (
    <div className="window-controls">
      <button title="Свернуть" aria-label="Свернуть" onClick={() => void appWindow?.minimize().catch(notify)}>
        <Minus />
      </button>
      <button title={label} aria-label={label} onClick={maximize}>
        {maximized ? <Copy /> : <Square />}
      </button>
      <button title="Закрыть окно" aria-label="Закрыть окно" onClick={close}>
        <X />
      </button>
    </div>
  )
}

function AppMenu({ label, children }: { label: string; children: ReactNode }) {
  return (
    <Menu>
      <MenuTrigger>{label}</MenuTrigger>
      <MenuContent className="title-menu" align="start" sideOffset={5}>{children}</MenuContent>
    </Menu>
  )
}

const edits = [
  ['undo', 'Отменить', `${modifier} Z`], ['redo', 'Повторить', macOS ? '⇧⌘ Z' : 'Ctrl Y'],
  ['cut', 'Вырезать', `${modifier} X`], ['copy', 'Копировать', `${modifier} C`],
  ['paste', 'Вставить', `${modifier} V`], ['selectAll', 'Выделить всё', `${modifier} A`],
] as const

function EditMenu() {
  // The menu moves focus to its items. Remember the selection before the
  // trigger takes focus, including when tabbing into the menu from an input.
  const [field, setField] = useState<HTMLInputElement | HTMLTextAreaElement | null>(null)
  function remember(el: EventTarget | null) {
    setField(el instanceof HTMLTextAreaElement || (el instanceof HTMLInputElement && el.selectionStart !== null)
      ? el : null)
  }
  async function edit(command: string) {
    if (!field?.isConnected) return
    try {
      const text = command === 'paste' ? await navigator.clipboard.readText() : ''
      if (!field.isConnected) return
      field.focus()
      if (command === 'selectAll') field.select()
      else if (command === 'paste') document.execCommand('insertText', false, text)
      else document.execCommand(command)
    } catch (e) {
      notify(e)
    }
  }
  return (
    <Menu>
      <MenuTrigger onPointerDownCapture={() => remember(document.activeElement)}
        onFocus={(event) => remember(event.relatedTarget)}>
        Изменить
      </MenuTrigger>
      <MenuContent className="title-menu" align="start" sideOffset={5} finalFocus={field ?? 'trigger'}>
        {edits.map(([cmd, label, keys]) => (
          <MenuItem key={cmd} disabled={!field || (field.readOnly && cmd !== 'copy' && cmd !== 'selectAll')}
            onSelect={() => void edit(cmd)}>
            {label}<MenuShortcut>{keys}</MenuShortcut>
          </MenuItem>
        ))}
      </MenuContent>
    </Menu>
  )
}

export function Titlebar({ open, toggle }: { open: boolean; toggle: () => void }) {
  const { history, id, navigate, create } = useSessions()
  const git = useGit((s) => s.open)
  const { checkNow, phase, version } = useUpdates()
  const about = useRef<HTMLDialogElement>(null)
  const sidebar = open ? 'Свернуть панель' : 'Показать панель'
  const common = (
    <>
      <MenuItem onSelect={() => void create()}>Новый чат<MenuShortcut>{modifier} N</MenuShortcut></MenuItem>
      <MenuItem onSelect={() => useSettings.getState().open('general')}>
        Настройки<MenuShortcut>{modifier} ,</MenuShortcut>
      </MenuItem>
    </>
  )
  return (
    <div className={macOS ? 'titlebar macos' : 'titlebar'}>
      <button title={sidebar} aria-label={sidebar} aria-expanded={open} onClick={toggle}><PanelLeft /></button>
      <button title="Назад" aria-label="Назад" disabled={history.index <= 0}
        onClick={() => navigate(-1)}><ArrowLeft /></button>
      <button title="Вперёд" aria-label="Вперёд" disabled={history.index >= history.ids.length - 1}
        onClick={() => navigate(1)}><ArrowRight /></button>
      <AppMenu label="Действия">
        {common}
        {!macOS && <MenuItem disabled={phase !== 'idle'} onSelect={() => void checkNow()}>Проверить обновления</MenuItem>}
      </AppMenu>
      <AppMenu label="Файл">
        {common}
        <MenuSeparator />
        <MenuItem onSelect={close}>Закрыть окно<MenuShortcut>{macOS ? '⌘ W' : 'Alt F4'}</MenuShortcut></MenuItem>
      </AppMenu>
      <EditMenu />
      <AppMenu label="Просмотр">
        <MenuCheckboxItem value="sidebar" checked={open} onCheckedChange={toggle} closeOnSelect>
          Боковая панель<MenuItemIndicator>✓</MenuItemIndicator>
        </MenuCheckboxItem>
        <MenuCheckboxItem value="git" checked={git} disabled={!id} onCheckedChange={useGit.getState().show} closeOnSelect>
          Панель Git<MenuItemIndicator>✓</MenuItemIndicator>
        </MenuCheckboxItem>
      </AppMenu>
      <AppMenu label="Помощь">
        <MenuItem onSelect={() => about.current?.showModal()}>О программе</MenuItem>
        <MenuItem onSelect={() => void call('open_link', {
          url: 'https://github.com/rraild/burmalda-ai-code',
        }).catch(notify)}>GitHub</MenuItem>
      </AppMenu>
      <div className="window-drag" onMouseDown={(event) => {
        if (event.button !== 0) return
        event.preventDefault()
        if (event.detail === 2) maximize()
        else void appWindow?.startDragging().catch(notify)
      }} />
      {!macOS && <WindowControls />}
      <dialog ref={about} aria-label="О программе" className="window-about">
        <Info aria-hidden />
        <h2>Burmalda AI Code</h2>
        <p>Версия {version}</p>
        <button onClick={() => about.current?.close()}>Закрыть</button>
      </dialog>
    </div>
  )
}
