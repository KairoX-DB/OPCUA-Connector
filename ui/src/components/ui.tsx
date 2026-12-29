// Small pieces the pages share.
import { IconAlertTriangle, IconCheck, IconX } from '@tabler/icons-react'
import { useEffect, useRef, type ReactNode } from 'react'
import { createPortal } from 'react-dom'
import { Link } from 'react-router'
import type { Cert, Connection, ConnStatus } from '../api.ts'
import { useServer } from '../hooks.ts'
import type { HelpTopic } from '../help/topics.tsx'
import { Help } from './Help.tsx'
import Select from './Select.tsx'

export function PageHeader({ title, sub, help, children }: { title: string; sub?: ReactNode; help?: HelpTopic; children?: ReactNode }) {
  return (
    <header className="kx-header">
      <div className="me-auto">
        <div className="kx-help-label mb-0">
          <h1 className="kx-title">{title}</h1>
          {help && <Help topic={help} />}
        </div>
        {sub && <div className="kx-sub">{sub}</div>}
      </div>
      {children}
    </header>
  )
}

const STEPS = ['Password', 'Names', 'KairoX', 'OPC UA']

/** The steps of the first setup, with the current one marked. */
export function Steps({ at }: { at: number }) {
  return (
    <ol className="op-steps" aria-label="Setup steps">
      {STEPS.map((s, i) => (
        <li key={s} className={i < at ? 'done' : i === at ? 'on' : ''} aria-current={i === at ? 'step' : undefined}>
          {i < at ? <IconCheck size={15} aria-label="done" /> : `${i + 1}.`} {s}
        </li>
      ))}
    </ol>
  )
}

/** A field with its label, "?" and a hint below. */
export function Field({ label, help, hint, id, children }: { label: string; help?: HelpTopic; hint?: ReactNode; id?: string; children: ReactNode }) {
  return (
    <div className="op-field">
      <div className="kx-help-label">
        <label htmlFor={id}>{label}</label>
        {help && <Help topic={help} />}
      </div>
      {children}
      {hint && <div className="form-text">{hint}</div>}
    </div>
  )
}

export function Problem({ error, children }: { error?: Error | null; children?: ReactNode }) {
  if (!error && !children) return null
  return (
    <div className="op-problem" role="alert">
      <IconAlertTriangle size={17} aria-hidden="true" />
      <div>{error?.message ?? children}</div>
    </div>
  )
}

export function Empty({ title, children }: { title: string; children?: ReactNode }) {
  return (
    <div className="kx-empty">
      <strong>{title}</strong>
      {children}
    </div>
  )
}

export function Dialog({
  title,
  onClose,
  foot,
  wide,
  children,
}: {
  title: ReactNode
  onClose: () => void
  foot?: ReactNode
  wide?: boolean
  children: ReactNode
}) {
  const box = useRef<HTMLDivElement>(null)
  const close = useRef(onClose)
  useEffect(() => {
    close.current = onClose
  }, [onClose])
  useEffect(() => {
    const before = document.activeElement as HTMLElement | null
    const first = box.current?.querySelector<HTMLElement>('input, textarea, button.kx-select')
    ;(first ?? box.current)?.focus()
    const key = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && !e.defaultPrevented) close.current()
      if (e.key !== 'Tab' || !box.current) return
      // Keep Tab inside the dialog.
      const all = [...box.current.querySelectorAll<HTMLElement>('a[href], button, input, textarea')].filter(
        (el) => !el.hasAttribute('disabled') && el.offsetParent,
      )
      const [a, z] = [all[0], all[all.length - 1]]
      if (e.shiftKey ? document.activeElement === a : document.activeElement === z) {
        e.preventDefault()
        ;(e.shiftKey ? z : a)?.focus()
      }
    }
    document.addEventListener('keydown', key)
    return () => {
      document.removeEventListener('keydown', key)
      before?.focus()
    }
  }, [])
  // At the end of the page, so that it covers the menu too.
  return createPortal(
    <div className="kx-scrim">
      <div ref={box} tabIndex={-1} className={`kx-dialog kx-glass op-dialog${wide ? ' wide' : ''}`} role="dialog" aria-modal="true">
        <div className="kx-dialog-head">
          <h2 className="kx-panel-title me-auto">{title}</h2>
          <button type="button" className="kx-icon-btn plain" onClick={onClose} aria-label="Close">
            <IconX size={18} />
          </button>
        </div>
        <div className="op-dialog-body">{children}</div>
        {foot && <div className="kx-dialog-foot">{foot}</div>}
      </div>
    </div>,
    document.body,
  )
}

export function Confirm({
  title,
  action,
  busy,
  error,
  onYes,
  onClose,
  children,
}: {
  title: string
  action: string
  busy?: boolean
  error?: Error | null
  onYes: () => void
  onClose: () => void
  children: ReactNode
}) {
  return (
    <Dialog
      title={title}
      onClose={onClose}
      foot={
        <>
          <button type="button" className="btn btn-outline-secondary" onClick={onClose}>
            Cancel
          </button>
          <button type="button" className="btn btn-primary" disabled={busy} onClick={onYes}>
            {action}
          </button>
        </>
      }
    >
      {children}
      <Problem error={error} />
    </Dialog>
  )
}

export const STATE: Record<string, { label: string; color: string }> = {
  connected: { label: 'Connected', color: 'var(--kx-ok)' },
  connecting: { label: 'Connecting…', color: 'var(--kx-warn)' },
  needs_trust: { label: 'Certificate to check', color: 'var(--kx-warn)' },
  problem: { label: 'Not connected', color: 'var(--kx-bad)' },
  off: { label: 'Paused', color: 'var(--kx-muted)' },
}

export function StateBadge({ c }: { c: ConnStatus | undefined }) {
  const s = STATE[c?.status?.state ?? 'connecting']
  return (
    <span className="op-state">
      <span className="kx-dot" style={{ background: s.color }} />
      {s.label}
    </span>
  )
}

export function QualityBadge({ quality }: { quality: string | null | undefined }) {
  if (!quality) return null
  const color = quality === 'good' ? 'var(--kx-ok)' : quality === 'bad' ? 'var(--kx-bad)' : 'var(--kx-warn)'
  return (
    <span className="op-state">
      <span className="kx-dot" style={{ background: color }} />
      {quality}
    </span>
  )
}

const day = (s: string | null) => (s ? new Date(s).toLocaleDateString('en-GB', { day: 'numeric', month: 'short', year: 'numeric' }) : 'unknown')

export function CertDetails({ cert }: { cert: Cert }) {
  return (
    <div className="op-cert">
      <dl>
        <dt>Issued to</dt>
        <dd>{cert.subject}</dd>
        <dt>Valid</dt>
        <dd>
          {day(cert.not_before)} to {day(cert.not_after)}
        </dd>
        {cert.key_bits && (
          <>
            <dt>Key</dt>
            <dd>{cert.key_bits} bits</dd>
          </>
        )}
        <dt>Thumbprint</dt>
        <dd className="op-mono">{cert.thumbprint}</dd>
      </dl>
      {cert.warnings.map((w) => (
        <Problem key={w}>{w}</Problem>
      ))}
    </div>
  )
}

/** Choose the server a page is about. */
export function ServerSelect({ all, conn, setId }: { all: Connection[]; conn: Connection; setId: (id: string) => void }) {
  if (all.length < 2) return null
  return (
    <Select aria-label="OPC UA server" style={{ width: 180 }} value={conn.id} onChange={(e) => setId(e.target.value)}>
      {all.map((c) => (
        <option key={c.id} value={c.id}>
          {c.name}
        </option>
      ))}
    </Select>
  )
}

/** Pages about one server: show the page, or how to add the first server. */
export function WithServer({ title, help, children }: { title: string; help: HelpTopic; children: (s: ReturnType<typeof useServer> & { conn: Connection }) => ReactNode }) {
  const s = useServer()
  if (s.conn) return children({ ...s, conn: s.conn })
  return (
    <>
      <PageHeader title={title} help={help} />
      <section className="kx-panel kx-glass flex-fill">
        {!s.loading && (
          <Empty title="No OPC UA server yet">
            <Link to="/servers">Add your first server</Link>
          </Empty>
        )}
      </section>
    </>
  )
}
