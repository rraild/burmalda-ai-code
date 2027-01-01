import { memo, useEffect, useMemo, useRef, useState } from 'react'
import ReactMarkdown, { type Components } from 'react-markdown'
import remarkGfm from 'remark-gfm'
import { Check, Copy } from 'lucide-react'
import { call } from './ipc'
import { modifier } from './platform'
import { notify } from '../stores/chatStore'

type Highlighter = (typeof import('highlight.js/lib/common'))['default']
let loaded: Promise<Highlighter> | undefined

function loadHighlighter() {
  return (loaded ??= Promise.all([
    import('highlight.js/lib/common'),
    import('highlight.js/lib/languages/powershell'),
  ]).then(([{ default: hljs }, { default: powershell }]) => {
    hljs.registerLanguage('powershell', powershell)
    hljs.registerAliases(['ps1', 'pwsh'], { languageName: 'powershell' })
    return hljs
  }))
}

const CodeBlock = memo(function CodeBlock({ code, lang }: { code: string; lang: string }) {
  const [hljs, set] = useState<Highlighter>()
  const [copied, mark] = useState(false)
  const timeout = useRef<number>(undefined)
  useEffect(() => {
    let live = true
    if (lang)
      void loadHighlighter()
        .then((h) => {
          if (live) set(h)
        })
        .catch(() => {})
    return () => {
      live = false
      clearTimeout(timeout.current)
    }
  }, [lang])
  const html = useMemo(() => {
    if (!hljs || code.length > 50000 || !hljs.getLanguage(lang)) return
    // Only highlight.js output may be rendered as HTML. Plain code stays a React text node.
    return hljs.highlight(code, { language: lang, ignoreIllegals: true }).value
  }, [hljs, code, lang])
  async function copy() {
    try {
      await navigator.clipboard.writeText(code)
      clearTimeout(timeout.current)
      mark(true)
      timeout.current = window.setTimeout(() => mark(false), 1700)
    } catch {
      notify(`Нет доступа к буферу обмена. Выделите код и нажмите ${modifier}+C.`)
    }
  }
  return (
    <div className="snippet">
      <div className="snippet-head">
        <span className="truncate">{lang || 'Код'}</span>
        <button onClick={copy}>
          {copied ? (
            <>
              <Check />
              Скопировано
            </>
          ) : (
            <>
              <Copy />
              Копировать
            </>
          )}
        </button>
      </div>
      <pre>{html ? <code dangerouslySetInnerHTML={{ __html: html }} /> : <code>{code}</code>}</pre>
    </div>
  )
})

const components: Components = {
  pre({ node, children }) {
    const block = node?.children[0]
    if (block?.type !== 'element' || block.tagName !== 'code') return <pre>{children}</pre>
    const text = block.children[0]
    const code = text?.type === 'text' ? text.value.replace(/\n$/, '') : ''
    const lang = String(block.properties.className ?? '').match(/\blanguage-([\w+#.-]+)/)?.[1] ?? ''
    return <CodeBlock code={code} lang={lang} />
  },
  a({ href, children }) {
    if (!href?.startsWith('https://')) return <span>{children}</span>
    return (
      <a
        href={href}
        title={href}
        onClick={(e) => {
          e.preventDefault()
          void call('open_link', { url: href }).catch(notify)
        }}
        onAuxClick={(e) => e.preventDefault()}
      >
        {children}
      </a>
    )
  },
  img({ alt }) {
    return alt ? <em>{alt}</em> : null
  },
  table({ children }) {
    return (
      <div className="table-wrap">
        <table>{children}</table>
      </div>
    )
  },
}

export const Markdown = memo(function Markdown({ text }: { text: string }) {
  return (
    <div className="markdown">
      <ReactMarkdown components={components} remarkPlugins={[remarkGfm]} skipHtml>
        {text}
      </ReactMarkdown>
    </div>
  )
})
