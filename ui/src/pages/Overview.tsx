import { IconArrowsLeftRight, IconDatabase, IconDeviceFloppy, IconServer2 } from '@tabler/icons-react'
import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import { Link } from 'react-router'
import type { Status } from '../api.ts'
import TimeChart from '../components/TimeChart.tsx'
import { Empty, PageHeader, Problem, StateBadge } from '../components/ui.tsx'
import { ago, bytes, count } from '../format.ts'
import { useIsAdmin, useStatus } from '../hooks.ts'

const KEEP = 300

/** Readings sent and received per second, from the counters. */
function useRates(s: Status | undefined) {
  const last = useRef<{ t: number; sent: number; got: number } | null>(null)
  const [rates, setRates] = useState<[number[], number[], number[]]>([[], [], []])
  useEffect(() => {
    if (!s) return
    const now = { t: s.now_ms / 1000, sent: s.kairox.sent, got: s.connections.reduce((n, c) => n + c.received, 0) }
    const old = last.current
    if (old && now.t <= old.t) return
    last.current = now
    // The counters start again with the connector.
    if (!old || now.sent < old.sent || now.got < old.got) return
    const dt = now.t - old.t
    setRates(([t, a, b]) => [
      [...t, now.t].slice(-KEEP),
      [...a, (now.got - old.got) / dt].slice(-KEEP),
      [...b, (now.sent - old.sent) / dt].slice(-KEEP),
    ])
  }, [s])
  return rates
}

function Kpi({ icon, label, value, note }: { icon: ReactNode; label: string; value: ReactNode; note?: ReactNode }) {
  return (
    <div className="kx-kpi kx-glass">
      <div className="kx-kpi-label">
        {icon}
        {label}
      </div>
      <div className="kx-kpi-value kx-num">{value}</div>
      <div className="kx-kpi-note">{note}</div>
    </div>
  )
}

const LINES = [
  { label: 'Received from the servers', area: true },
  { label: 'Stored in KairoX', dash: true },
]

export default function Overview() {
  const { data: s, error } = useStatus()
  const admin = useIsAdmin()
  const rates = useRates(s)
  const chart = useMemo(() => rates as [number[], ...number[][]], [rates])
  if (!s) return <Problem error={error} />
  const k = s.kairox
  const on = s.connections.filter((c) => c.status?.state === 'connected').length
  const recording = s.connections.reduce((n, c) => n + c.recording, 0)
  const problems = s.connections.reduce((n, c) => n + c.problems, 0)
  const rate = rates[1].slice(-5)
  return (
    <>
      <PageHeader title="Overview" help="overview" sub={`Running for ${ago(s.now_ms - s.started_ms)}`}>
        {admin && (!k.url || !s.connections.length) && (
          <Link to="/setup" className="btn btn-primary">
            Finish the setup
          </Link>
        )}
      </PageHeader>
      <Problem error={error} />
      <div className="kx-kpis">
        <Kpi
          icon={<IconDatabase size={18} />}
          label="KairoX"
          value={
            <span className="d-flex align-items-center gap-2">
              <span className="kx-dot" style={{ background: !k.url || !(k.state.ok || k.state.problem) ? 'var(--kx-muted)' : k.state.ok ? 'var(--kx-ok)' : 'var(--kx-bad)' }} />
              {!k.url ? 'Not set' : k.state.ok ? 'Storing' : k.state.problem ? 'Not reached' : 'Ready'}
            </span>
          }
          note={k.url ? k.url : <Link to="/settings">Connect to KairoX</Link>}
        />
        <Kpi
          icon={<IconServer2 size={18} />}
          label="OPC UA servers"
          value={s.connections.length ? `${on} of ${s.connections.length}` : 'None'}
          note={s.connections.length ? 'connected' : <Link to="/servers">Add a server</Link>}
        />
        <Kpi
          icon={<IconArrowsLeftRight size={18} />}
          label="Readings per second"
          value={rate.length ? count(Math.round(rate.reduce((a, b) => a + b, 0) / rate.length)) : '…'}
          note={
            <>
              {count(recording)} variables recorded
              {problems > 0 && (
                <>
                  , <Link to="/recorded?problems=1">{count(problems)} with a problem</Link>
                </>
              )}
            </>
          }
        />
        <Kpi
          icon={<IconDeviceFloppy size={18} />}
          label="Waiting on disk"
          value={count(k.waiting + s.alarms.waiting)}
          note={
            s.alarms.waiting
              ? `${count(k.waiting)} readings, ${count(s.alarms.waiting)} alarm steps`
              : k.waiting
                ? `readings, ${bytes(k.disk_bytes)}`
                : 'everything is stored'
          }
        />
      </div>
      {k.state.problem && <Problem>{k.state.problem}</Problem>}
      {k.lost > 0 && (
        <Problem>
          {count(k.lost)} readings were not stored. {k.last_refusal}
        </Problem>
      )}
      {(k.url || s.alarms.waiting > 0) && s.alarms.state.problem && <Problem>Alarms: {s.alarms.state.problem} {count(s.alarms.waiting)} wait on disk.</Problem>}
      {s.alarms.lost > 0 && (
        <Problem>
          {count(s.alarms.lost)} alarm steps or events were not stored. {s.alarms.last_refusal}
        </Problem>
      )}
      <div className="op-overview">
        <section className="kx-panel kx-glass">
          <h2 className="kx-panel-title">Readings per second</h2>
          {chart[0].length < 2 ? <Empty title="Collecting…" /> : <TimeChart data={chart} series={LINES} />}
        </section>
        <section className="kx-panel kx-glass">
          <h2 className="kx-panel-title">Servers</h2>
          <div className="op-scroll">
            {s.connections.length === 0 && <Empty title="No OPC UA server yet" />}
            {s.connections.map((c) => (
              <Link key={c.id} to={`/servers?id=${c.id}`} className="op-server kx-chip">
                <div className="d-flex align-items-center gap-2">
                  <strong className="text-truncate me-auto">{c.name}</strong>
                  <StateBadge c={c} />
                </div>
                <div className="kx-sub text-truncate">{c.url}</div>
                <div className="kx-sub">
                  {count(c.recording)} variables recorded{c.pending > 0 && `, ${count(c.pending)} new ones wait for your yes`}
                </div>
                {c.alarms && c.alarms.state !== 'off' && <div className="kx-sub">{count(c.alarms.open)} open alarms</div>}
                {c.status?.problem && <div className="op-warn">{c.status.problem}</div>}
              </Link>
            ))}
          </div>
        </section>
      </div>
    </>
  )
}
