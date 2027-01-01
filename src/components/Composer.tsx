import {
  ArrowUp,
  Square,
  Mic,
  Check,
  X,
  Paperclip,
  LoaderCircle,
  ImagePlus,
  Command as CommandIcon,
  FileText,
  Shield,
  Box,
} from 'lucide-react'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { createPortal } from 'react-dom'
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ClipboardEvent,
} from 'react'
import { microphone, useVoice } from '../stores/voiceStore'
import { VoicePreview } from './VoicePreview'
import { AccessPicker, Approval } from './AccessPicker'
import { blank, cancel, useChat } from '../stores/chatStore'
import { ModelMenu } from './ModelPicker'
import { QueuePanel } from './QueuePanel'
import { PlanPanel } from './PlanPanel'
import { ContextMeter } from './ContextMeter'
import { AttachmentThumb } from './AttachmentThumb'
import { useSessions } from '../stores/sessionStore'
import { useCommands } from '../stores/commandStore'
import type {
  Access,
  Attachment,
  Command,
  ImportResult,
  Model,
} from '../lib/types'
import { call, desktop } from '../lib/ipc'
import { notify } from '../stores/chatStore'
import {
  ACCESS_MODES,
  BUILTIN_COMMANDS,
  BUILTIN_NAMES,
  commandArgsAt,
  commandAt,
  filterFiles,
  findModel,
  mentionAt,
  mentionToken,
  nextAccess,
  parseAccess,
  parseSlash,
  type BuiltinName,
  type SlashInput,
} from '../lib/commands'
import {
  MAX_ATTACHMENTS,
  MAX_SOURCE_BYTES,
  isImageFile,
  readFileAsDataUrl,
} from '../lib/attachments'

const EMPTY_COMMANDS: Command[] = []
const EMPTY_FILES: string[] = []

type MenuItem =
  | {
      kind: 'builtin'
      key: string
      name: BuiltinName
      description: string
      hint: string
    }
  | {
      kind: 'custom'
      key: string
      name: string
      description: string
      argumentHint: string
      scope: 'global' | 'project'
    }
  | { kind: 'mode'; key: string; value: Access; label: string }
  | { kind: 'model'; key: string; id: string; name: string }
  | { kind: 'file'; key: string; path: string }

interface SuggestMenu {
  key: string
  kind: 'commands' | 'args' | 'files'
  heading: string
  hint: string
  items: MenuItem[]
}

function notifyErrors(errors: string[]) {
  if (!errors.length) return
  const lines = errors.slice(0, 4)
  if (errors.length > lines.length) lines.push(`и ещё ${errors.length - lines.length}`)
  notify(lines.join('\n'))
}

export function Composer({
  id,
  disabled,
  model,
  models,
  select,
}: {
  id: string
  disabled: boolean
  model: string
  models: Model[]
  select: (s: string, effort?: string) => void
}) {
  const effort = useSessions((s) => s.effort)
  const { draft, run, pending, approval, attachments } = useChat((s) => s.chats[id] ?? blank)
  const phase = useVoice((s) => s.state),
    active = phase !== 'idle',
    recording = phase === 'recording'
  const [importing, setImporting] = useState(false)
  const [drop, setDrop] = useState(false)
  const access = useSessions((s) => s.sessions.find((row) => row.id === id)?.access ?? 'ask')
  const workspaceId = useSessions(
    (s) => s.sessions.find((row) => row.id === id)?.workspaceId ?? '',
  )
  const commands = useCommands((s) => (s.commandsFor === id ? s.commands : EMPTY_COMMANDS))
  const files = useCommands((s) => (s.filesFor === id ? s.files : EMPTY_FILES))
  const [modelMenu, setModelMenu] = useState(false)
  const [caret, setCaret] = useState(0)
  const [picked, setPicked] = useState(0)
  const [dismissed, setDismissed] = useState('')
  const ref = useRef<HTMLTextAreaElement>(null)
  const composerRef = useRef<HTMLDivElement>(null)
  const listRef = useRef<HTMLUListElement>(null)
  const pendingCaret = useRef<number | null>(null)
  const [placement, setPlacement] = useState<{
    left: number
    width: number
    top?: number
    bottom?: number
    maxHeight: number
  } | null>(null)
  const attachmentsList = attachments ?? []
  const full = attachmentsList.length >= MAX_ATTACHMENTS
  const setDraft = (draft: string) => useChat.getState().patch(id, { draft })
  const clearDraft = () => {
    setCaret(0)
    setDraft('')
  }

  const replaceRange = (start: number, end: number, text: string) => {
    const next = draft.slice(0, start) + text + draft.slice(end)
    const cursor = start + text.length
    pendingCaret.current = cursor
    setCaret(cursor)
    setDraft(next)
  }

  async function runCommand(input: SlashInput) {
    const name = input.name.toLowerCase()
    const args = input.args.trim()
    if (BUILTIN_NAMES.has(name)) {
      if (name === 'new') {
        clearDraft()
        await useSessions.getState().create()
        return
      }
      if (name === 'help') {
        clearDraft()
        useCommands.getState().setHelpOpen(true)
        return
      }
      if (name === 'mode') {
        const mode = args ? parseAccess(args) : nextAccess(access)
        if (!mode) {
          notify(`Неизвестный режим: ${args}. Доступны: ask, auto, full.`)
          return
        }
        try {
          await call('sessions_access', { sessionId: id, access: mode })
          await useSessions.getState().refresh()
          clearDraft()
        } catch (e) {
          notify(e)
        }
        return
      }
      if (name === 'model') {
        if (!args) {
          clearDraft()
          setModelMenu(true)
          return
        }
        const found = findModel(models, args)
        if (!found) {
          notify(`Модель не найдена: ${args}`)
          return
        }
        select(found.id)
        clearDraft()
        return
      }
      if (name === 'compact') {
        if (run || pending) {
          notify('Дождитесь окончания ответа или остановите генерацию')
          return
        }
        clearDraft()
        try {
          await call('compact_session', { sessionId: id, model })
          notify('Контекст сжат')
        } catch (e) {
          notify(e)
        }
        return
      }
      return
    }
    const custom = commands.find((command) => command.name === name)
    if (!custom) {
      notify(
        `Команда не найдена: /${name}. Введите /help, чтобы увидеть доступные команды.`,
      )
      return
    }
    try {
      const expanded = await call<string>('commands_expand', {
        sessionId: id,
        name,
        arguments: args,
      })
      if (!expanded.trim()) {
        notify(`Команда /${name} не содержит текста`)
        return
      }
      // Attachments are kept: the expanded template is sent as a normal message.
      await useChat.getState().send(id, expanded, model)
    } catch (e) {
      notify(e)
    }
  }

  const send = () => {
    if (disabled || active) return
    const trimmed = draft.trim()
    if (trimmed.startsWith('/')) {
      const parsed = parseSlash(trimmed)
      if (!parsed || !parsed.name) {
        notify('Команда не найдена. Введите /help, чтобы увидеть доступные команды.')
        return
      }
      void runCommand(parsed).catch(notify)
      return
    }
    if (trimmed || attachmentsList.length)
      void useChat.getState().send(id, draft, model)
  }

  // Suggestion menu: custom/built-in commands after `/`, their fixed
  // arguments after `/model ` and `/mode `, and workspace files after `@`.
  const menu = useMemo<SuggestMenu | null>(() => {
    if (disabled) return null
    const key = `${caret}:${draft}`
    if (dismissed === key) return null
    const command = commandAt(draft, caret)
    if (command) {
      const query = command.query
      const matches = (name: string) =>
        !query || name.startsWith(query) || name.includes(query)
      const items: Extract<MenuItem, { kind: 'builtin' | 'custom' }>[] = []
      for (const item of BUILTIN_COMMANDS)
        if (matches(item.name))
          items.push({
            kind: 'builtin',
            key: 'builtin:' + item.name,
            name: item.name,
            description: item.description,
            hint: item.hint,
          })
      for (const item of commands)
        if (matches(item.name))
          items.push({
            kind: 'custom',
            key: 'custom:' + item.name,
            name: item.name,
            description: item.description,
            argumentHint: item.argumentHint,
            scope: item.scope,
          })
      if (!items.length) return null
      if (query) {
        // Exact matches first, then prefix matches, then substring matches, so
        // `/mode` + Enter never picks `/model` just because it sorts earlier.
        const rank = (name: string) => (name === query ? 0 : name.startsWith(query) ? 1 : 2)
        items.sort((a, b) => rank(a.name) - rank(b.name))
      }
      return {
        key,
        kind: 'commands',
        heading: 'Команды',
        hint: '↑↓ · Enter · Tab',
        items,
      }
    }
    const args = commandArgsAt(draft, caret)
    if (args) {
      const query = args.query.trim().toLowerCase()
      if (args.name === 'mode') {
        const items: MenuItem[] = ACCESS_MODES.filter(
          (mode) =>
            !query ||
            mode.value.startsWith(query) ||
            mode.label.toLowerCase().includes(query) ||
            parseAccess(query) === mode.value,
        ).map((mode) => ({
          kind: 'mode',
          key: 'mode:' + mode.value,
          value: mode.value,
          label: mode.label,
        }))
        if (!items.length) return null
        return {
          key,
          kind: 'args',
          heading: 'Режим доступа',
          hint: '↑↓ · Enter',
          items,
        }
      }
      const matched = models.filter(
        (item) =>
          !query ||
          item.id.toLowerCase().includes(query) ||
          item.name.toLowerCase().includes(query),
      )
      matched.sort(
        (a, b) =>
          Number(
            !(
              a.id.toLowerCase().startsWith(query) ||
              a.name.toLowerCase().startsWith(query)
            ),
          ) -
          Number(
            !(
              b.id.toLowerCase().startsWith(query) ||
              b.name.toLowerCase().startsWith(query)
            ),
          ),
      )
      if (!matched.length) return null
      return {
        key,
        kind: 'args',
        heading: 'Модель',
        hint: '↑↓ · Enter',
        items: matched.slice(0, 12).map((item) => ({
          kind: 'model',
          key: 'model:' + item.id,
          id: item.id,
          name: item.name,
        })),
      }
    }
    const mention = mentionAt(draft, caret)
    if (mention) {
      const matched = filterFiles(files, mention.query, 40)
      if (!matched.length) return null
      return {
        key,
        kind: 'files',
        heading: 'Файлы проекта',
        hint: '↑↓ · Enter вставить',
        items: matched.map((path) => ({
          kind: 'file',
          key: 'file:' + path,
          path,
        })),
      }
    }
    return null
  }, [draft, caret, disabled, dismissed, commands, files, models])

  const menuKey = menu?.key ?? ''
  useEffect(() => {
    setPicked(0)
  }, [menuKey])

  const count = menu?.items.length ?? 0
  const index = count ? Math.max(0, Math.min(picked, count - 1)) : 0
  const current = menu?.items[index]
  const listboxId = `composer-suggest-${id}`
  const hasMenu = !!(menu && current)

  // The composer lives inside a scrollable wrapper, so the suggestion menu is
  // portaled to the document and anchored above (or below) the composer.
  useLayoutEffect(() => {
    if (!hasMenu) {
      setPlacement(null)
      return
    }
    const place = () => {
      const el = composerRef.current
      if (!el) return
      const r = el.getBoundingClientRect()
      const gap = 8
      const margin = 8
      const titlebar = document.querySelector('.titlebar.macos')?.getBoundingClientRect().bottom ?? 0
      const roomAbove = Math.max(0, r.top - gap - margin - titlebar)
      const roomBelow = Math.max(0, innerHeight - r.bottom - gap - margin)
      const above = roomAbove >= 180 || roomAbove >= roomBelow
      const preferred = Math.min(320, Math.round(innerHeight * 0.44))
      const maxHeight = Math.max(titlebar ? 0 : 120, Math.min(preferred, above ? roomAbove : roomBelow))
      const width = Math.min(r.width, innerWidth - margin * 2)
      const left = Math.max(margin, Math.min(r.left, innerWidth - margin - width))
      const next = above
        ? { left, width, bottom: innerHeight - r.top + gap, maxHeight }
        : { left, width, top: r.bottom + gap, maxHeight }
      setPlacement((prev) =>
        prev &&
        prev.left === next.left &&
        prev.width === next.width &&
        prev.maxHeight === next.maxHeight &&
        prev.top === next.top &&
        prev.bottom === next.bottom
          ? prev
          : next,
      )
    }
    place()
    window.addEventListener('resize', place)
    window.addEventListener('scroll', place, true)
    return () => {
      window.removeEventListener('resize', place)
      window.removeEventListener('scroll', place, true)
    }
  }, [hasMenu, menuKey])

  // Keep the keyboard-selected option visible inside the scrollable menu.
  useEffect(() => {
    const list = listRef.current
    const option = document.getElementById(`${listboxId}-opt-${index}`)
    if (!list || !option) return
    const box = list.getBoundingClientRect()
    const row = option.getBoundingClientRect()
    if (row.top < box.top + 4) list.scrollTop -= box.top + 4 - row.top
    else if (row.bottom > box.bottom - 4) list.scrollTop += row.bottom - box.bottom + 4
  }, [index, menuKey, listboxId])

  const choose = (item: MenuItem, how: 'enter' | 'tab') => {
    if (item.kind === 'file') {
      const mention = mentionAt(draft, caret)
      if (!mention) return
      const suffix = draft[caret] && /\s/.test(draft[caret]) ? '' : ' '
      replaceRange(mention.start, caret, mentionToken(item.path) + suffix)
      return
    }
    if (item.kind === 'builtin' || item.kind === 'custom') {
      if (how === 'tab') {
        const suffix = draft[caret] && /\s/.test(draft[caret]) ? '' : ' '
        replaceRange(0, caret, `/${item.name}${suffix}`)
        return
      }
      const parsed = parseSlash(draft)
      const args = parsed && parsed.name === item.name ? parsed.args : ''
      void runCommand({ name: item.name, args }).catch(notify)
      return
    }
    if (item.kind === 'mode')
      void runCommand({ name: 'mode', args: item.value }).catch(notify)
    else void runCommand({ name: 'model', args: item.id }).catch(notify)
  }

  // Load custom commands and mention files for the session/workspace and
  // refresh them when the window regains focus, so new files appear without
  // restarting the app.
  useEffect(() => {
    if (!desktop || disabled || !id) return
    void useCommands.getState().load(id)
    const refresh = () => {
      if (document.visibilityState === 'visible') void useCommands.getState().load(id)
    }
    window.addEventListener('focus', refresh)
    document.addEventListener('visibilitychange', refresh)
    return () => {
      window.removeEventListener('focus', refresh)
      document.removeEventListener('visibilitychange', refresh)
    }
  }, [id, workspaceId, disabled])

  const importPaths = useCallback(
    async (paths: string[]) => {
      if (!paths.length || disabled) return
      setImporting(true)
      try {
        const result = await call<ImportResult>('attachments_add_files', {
          sessionId: id,
          paths,
        })
        useChat.getState().addAttachments(id, result.added ?? [])
        notifyErrors(result.errors ?? [])
      } catch (e) {
        notify(e)
      } finally {
        setImporting(false)
      }
    },
    [id, disabled],
  )

  const importFiles = useCallback(
    async (list: File[]) => {
      if (!list.length || disabled) return
      const current = useChat.getState().chats[id]?.attachments ?? []
      const room = Math.max(0, MAX_ATTACHMENTS - current.length)
      const errors: string[] = []
      if (list.length > room)
        errors.push(`К одному сообщению можно прикрепить не больше ${MAX_ATTACHMENTS} изображений`)
      const take = list.slice(0, room)
      if (!take.length) {
        notifyErrors(errors)
        return
      }
      setImporting(true)
      try {
        for (const file of take) {
          const name = file.name || 'Вставка.png'
          if (file.size > MAX_SOURCE_BYTES) {
            errors.push(`${name}: Файл больше 20 МБ`)
            continue
          }
          try {
            const dataUrl = await readFileAsDataUrl(file)
            const added = await call<Attachment>('attachments_add_bytes', {
              sessionId: id,
              name,
              dataBase64: dataUrl,
            })
            useChat.getState().addAttachments(id, [added])
          } catch (e) {
            errors.push(`${name}: ${String(e)}`)
          }
        }
      } finally {
        setImporting(false)
      }
      notifyErrors(errors)
    },
    [id, disabled],
  )

  const pick = async () => {
    if (disabled || importing || full) return
    try {
      const paths = await call<string[]>('attachments_pick')
      if (paths?.length) await importPaths(paths)
    } catch (e) {
      notify(e)
    }
  }

  const onPaste = (e: ClipboardEvent) => {
    const data = e.clipboardData
    if (!data || disabled) return
    const list: File[] = []
    for (const item of Array.from(data.items ?? [])) {
      if (item.kind !== 'file') continue
      const file = item.getAsFile()
      if (file && isImageFile(file)) list.push(file)
    }
    if (!list.length) return
    e.preventDefault()
    void importFiles(list)
  }

  useEffect(() => {
    if (!desktop || disabled) return
    let alive = true
    let off: (() => void) | undefined
    getCurrentWebview()
      .onDragDropEvent((event) => {
        const p = event.payload
        if (p.type === 'enter' || p.type === 'over') setDrop(true)
        else if (p.type === 'drop') {
          setDrop(false)
          if (p.paths?.length) void importPaths(p.paths)
        } else setDrop(false)
      })
      .then((unlisten) => {
        if (alive) off = unlisten
        else unlisten()
      })
      .catch(() => {})
    return () => {
      alive = false
      setDrop(false)
      off?.()
    }
  }, [disabled, importPaths])

  useLayoutEffect(() => {
    const box = ref.current!
    box.style.height = 'auto'
    box.style.height = box.scrollHeight + 'px'
  }, [draft])
  useLayoutEffect(() => {
    const box = ref.current
    if (pendingCaret.current === null || !box) return
    const position = Math.min(pendingCaret.current, box.value.length)
    pendingCaret.current = null
    box.focus()
    box.setSelectionRange(position, position)
    setCaret(position)
  }, [draft])
  useLayoutEffect(() => {
    if (!disabled && !active) ref.current?.focus()
  }, [id, disabled, active])
  useLayoutEffect(() => {
    setImporting(false)
    setDrop(false)
    setModelMenu(false)
    setDismissed('')
    setPicked(0)
    setCaret(useChat.getState().chats[id]?.draft.length ?? 0)
  }, [id])
  return (
    <>
      {approval && <Approval key={approval.requestId} event={approval} />}
      <PlanPanel key={id} id={id} />
      <QueuePanel id={id} disabled={disabled} />
      <div ref={composerRef} className="composer column" onPaste={onPaste}>
        {attachmentsList.length > 0 && (
          <ul className="attachments" aria-label="Прикреплённые изображения">
            {attachmentsList.map((a, index) => (
              <li key={a.id} className="attachment-chip">
                <AttachmentThumb att={a} variant="chip" />
                <button
                  type="button"
                  className="attachment-remove"
                  onClick={() => {
                    void useChat
                      .getState()
                      .removeAttachment(id, a.id)
                      .then(() => {
                        requestAnimationFrame(() => {
                          const buttons =
                            document.querySelectorAll<HTMLButtonElement>('.attachment-remove')
                          const next =
                            buttons[Math.min(index, buttons.length - 1)] ??
                            document.querySelector<HTMLButtonElement>('.composer .attach')
                          next?.focus()
                        })
                      })
                  }}
                  aria-label={`Убрать ${a.name}`}
                  title="Убрать"
                >
                  <X aria-hidden />
                </button>
              </li>
            ))}
          </ul>
        )}
        <textarea
          ref={ref}
          rows={2}
          value={draft}
          disabled={disabled}
          aria-label="Сообщение"
          aria-autocomplete="list"
          aria-expanded={!!menu}
          aria-controls={menu ? listboxId : undefined}
          aria-activedescendant={menu && current ? `${listboxId}-opt-${index}` : undefined}
          autoComplete="off"
          placeholder={
            attachmentsList.length ? 'Добавьте подпись к изображению…' : 'Опишите задачу…'
          }
          onChange={(e) => {
            setDraft(e.target.value)
            setCaret(e.target.selectionStart ?? e.target.value.length)
          }}
          onSelect={(e) => setCaret(e.currentTarget.selectionStart ?? e.currentTarget.value.length)}
          onKeyDown={(e) => {
            if (e.nativeEvent.isComposing) return
            if (menu && count) {
              if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
                e.preventDefault()
                const delta = e.key === 'ArrowDown' ? 1 : -1
                setPicked((value) => (Math.min(value, count - 1) + delta + count) % count)
                return
              }
              if (e.key === 'Enter' && !e.shiftKey) {
                e.preventDefault()
                if (current) choose(current, 'enter')
                return
              }
              if (e.key === 'Tab' && !e.shiftKey) {
                e.preventDefault()
                if (current) choose(current, 'tab')
                return
              }
              if (e.key === 'Escape') {
                e.preventDefault()
                e.stopPropagation()
                setDismissed(menu.key)
                return
              }
            }
            if (e.key === 'Enter' && !e.shiftKey) {
              e.preventDefault()
              send()
            }
          }}
        />
        {hasMenu &&
          placement &&
          createPortal(
            <ul
              ref={listRef}
              id={listboxId}
              className="composer-suggest"
              role="listbox"
              aria-label={menu.heading}
              style={{
                left: placement.left,
                width: placement.width,
                top: placement.top,
                bottom: placement.bottom,
                maxHeight: placement.maxHeight,
              }}
            >
            <li className="composer-suggest-head" role="presentation">
              <span>{menu.heading}</span>
              <span className="composer-suggest-keys">{menu.hint} · Esc</span>
            </li>
            {menu.items.map((item, i) => {
              const selected = i === index
              const domId = `${listboxId}-opt-${i}`
              return (
                <li
                  key={item.key}
                  id={domId}
                  role="option"
                  aria-selected={selected}
                  className="composer-suggest-item"
                  title={item.kind === 'file' ? item.path : undefined}
                  onMouseEnter={() => setPicked(i)}
                  onMouseDown={(e) => {
                    e.preventDefault()
                    choose(item, 'enter')
                  }}
                >
                  {item.kind === 'file' ? (
                    <>
                      <FileText aria-hidden />
                      <span className="suggest-copy">
                        <span className="suggest-main">
                          <span className="suggest-path">{item.path}</span>
                        </span>
                      </span>
                      <span className="suggest-action" aria-hidden>
                        ↵
                      </span>
                    </>
                  ) : item.kind === 'mode' ? (
                    <>
                      <Shield aria-hidden />
                      <span className="suggest-copy">
                        <span className="suggest-main">
                          <span className="suggest-name">{item.value}</span>
                        </span>
                        <span className="suggest-desc">{item.label}</span>
                      </span>
                      <span className="suggest-action" aria-hidden>
                        ↵
                      </span>
                    </>
                  ) : item.kind === 'model' ? (
                    <>
                      <Box aria-hidden />
                      <span className="suggest-copy">
                        <span className="suggest-main">
                          <span className="suggest-name">{item.id}</span>
                        </span>
                        <span className="suggest-desc">{item.name}</span>
                      </span>
                      <span className="suggest-action" aria-hidden>
                        ↵
                      </span>
                    </>
                  ) : (
                    <>
                      <CommandIcon aria-hidden />
                      <span className="suggest-copy">
                        <span className="suggest-main">
                          <span className="suggest-name">
                            /{item.name}
                            {item.kind === 'custom' && item.argumentHint
                              ? ' ' + item.argumentHint
                              : ''}
                          </span>
                          {item.kind === 'builtin' && item.hint && (
                            <span className="suggest-hint">{item.hint}</span>
                          )}
                          {item.kind === 'custom' && (
                            <span className="suggest-badge">
                              {item.scope === 'project' ? 'проект' : 'глобально'}
                            </span>
                          )}
                        </span>
                        <span className="suggest-desc">
                          {item.description || 'Без описания'}
                        </span>
                      </span>
                      <span className="suggest-action" aria-hidden>
                        ↵ / Tab
                      </span>
                    </>
                  )}
                </li>
              )
            })}
            </ul>,
            document.body,
          )}
        <VoicePreview />
        <div className="composer-actions">
          <ModelMenu
            key={id}
            {...{ model, models, effort, select }}
            open={modelMenu}
            onOpenChange={setModelMenu}
          />
          <AccessPicker
            key={'access:' + id}
            disabled={!!run || pending}
            value={access}
            select={(access) => {
              void call('sessions_access', { sessionId: id, access })
                .then(useSessions.getState().refresh)
                .catch(notify)
            }}
          />
          <ContextMeter key={'context:' + id} id={id} model={model} models={models} />
          <button
            type="button"
            className="icon attach ml-auto"
            disabled={disabled || importing || full}
            aria-label={
              attachmentsList.length
                ? `Прикрепить изображения (${attachmentsList.length} из ${MAX_ATTACHMENTS})`
                : 'Прикрепить изображения'
            }
            title={
              full
                ? `Достигнут лимит: ${MAX_ATTACHMENTS} изображений`
                : 'Прикрепить изображения (можно вставить или перетащить)'
            }
            onClick={() => void pick()}
          >
            {importing ? <LoaderCircle className="animate-spin" /> : <Paperclip />}
          </button>
          <button
            type="button"
            className={'icon mic ' + (recording ? 'live' : '')}
            disabled={!active && disabled}
            aria-pressed={active}
            title={
              recording
                ? 'Завершить диктовку'
                : active
                  ? 'Отменить диктовку'
                  : 'Диктовать сообщение'
            }
            onClick={() => microphone(id)}
          >
            {recording ? <Check /> : active ? <X /> : <Mic />}
          </button>
          {run && (
            <button
              type="button"
              className="stop"
              onClick={() => cancel(run)}
              title="Остановить (Esc)"
              aria-label="Остановить генерацию"
            >
              <Square fill="currentColor" />
            </button>
          )}
          <button
            type="button"
            className="send"
            title={run || pending ? 'Уточнить текущую задачу (Enter)' : 'Отправить (Enter)'}
            aria-label={run || pending ? 'Уточнить текущую задачу' : 'Отправить сообщение'}
            onClick={send}
            disabled={
              disabled || (!draft.trim() && !attachmentsList.length) || active
            }
          >
            <ArrowUp />
          </button>
        </div>
      </div>
      {drop && (
        <div className="drop-overlay" role="status">
          <div className="drop-card">
            <ImagePlus aria-hidden />
            <span>Отпустите изображения, чтобы прикрепить</span>
          </div>
        </div>
      )}
    </>
  )
}
