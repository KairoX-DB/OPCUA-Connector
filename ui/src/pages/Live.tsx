import { IconPlayerPause, IconPlayerPlay, IconPlus, IconRefresh, IconX } from '@tabler/icons-react'
import { useMutation, useQuery } from '@tanstack/react-query'
import { useEffect, useMemo, useRef, useState } from 'react'
import { Link } from 'react-router'
import { api, type Connection, type Group, type Live, type Row } from '../api.ts'
import Select from '../components/Select.tsx'
import TimeChart from '../components/TimeChart.tsx'
import { Dialog, Empty, Field, PageHeader, Problem, QualityBadge, ServerSelect, WithServer } from '../components/ui.tsx'
import { ago, clock, count, show, speed } from '../format.ts'
import { MAX_WATCHED, useIsAdmin, useRefresh, useSettled, useStatus, useStored, useWatched, type Watched } from '../hooks.ts'

export default function LiveView() {
  return (
    <WithServer title="Live view" help="live">
      {(s) => <View key={s.conn.id} conn={s.conn} groups={s.settings?.groups ?? []} pick={<ServerSelect {...s} />} />}
    </WithServer>
  )
}

/** What was seen of one variable since the page opened. */
interface Seen {
  at: number[]
  values: (number | null)[]
  changes: number
  since: number
  last: string
}
const KEEP = 1800

function View({ conn, groups, pick }: { conn: Connection; groups: Group[]; pick: React.ReactNode }) {
  const admin = useIsAdmin()
  const status = useStatus()
  const [watched, setWatched] = useWatched(conn.id)
  const [every, setEvery] = useStored('kairox-opcua-live-every', 1000)
  const [paused, setPaused] = useState(false)
  const [charted, setCharted] = useState<string[]>([])
  const [ticked, setTicked] = useState<Set<string>>(new Set())
  const [adding, setAdding] = useState(false)
  const nodes = useMemo(() => watched.map((w) => w.node), [watched])
  const live = useQuery({
    queryKey: ['live', conn.id, nodes],
    queryFn: () => api.read(conn.id, nodes),
    enabled: nodes.length > 0,
    refetchInterval: paused ? false : every,
    retry: false,
  })
  const recorded = useQuery({ queryKey: ['recorded', conn.id], queryFn: () => api.recorded(conn.id) })
  const known = useMemo(() => new Set(recorded.data?.nodes), [recorded.data])
  const seen = useRef(new Map<string, Seen>())
  const [tick, setTick] = useState(0)

  useEffect(() => {
    if (!live.data) return
    const now = Date.now()
    for (const l of live.data) {
      const key = JSON.stringify(l.value)
      const s = seen.current.get(l.node) ?? { at: [], values: [], changes: 0, since: now, last: key }
      if (s.last !== key) s.changes++
      s.last = key
      s.at.push(now / 1000)
      s.values.push(l.quality === 'bad' ? null : typeof l.value === 'number' ? l.value : typeof l.value === 'boolean' ? Number(l.value) : null)
      if (s.at.length > KEEP) {
        s.at.shift()
        s.values.shift()
      }
      seen.current.set(l.node, s)
    }
    setTick((t) => t + 1)
  }, [live.data])

  const byNode = useMemo(() => new Map(live.data?.map((l) => [l.node, l])), [live.data])
  const lines = (charted.length ? charted : nodes.slice(0, 1)).filter((n) => nodes.includes(n))
  const lineKey = lines.join('\n')
  const series = useMemo(
    () => lineKey.split('\n').map((n) => ({ label: watched.find((w) => w.node === n)?.path.slice(-2).join('.') ?? n })),
    [lineKey, watched],
  )
  const data = useMemo(() => {
    void tick
    const all = lineKey.split('\n').map((n) => seen.current.get(n))
    const at = [...new Set(all.flatMap((s) => s?.at ?? []))].sort((a, b) => a - b)
    const cols = all.map((s) => {
      const m = new Map(s?.at.map((t, i) => [t, s.values[i]]))
      return at.map((t) => m.get(t) ?? null)
    })
    return [at, ...cols] as [number[], ...(number | null)[][]]
  }, [lineKey, tick])

  const drop = (gone: Set<string>) => {
    setWatched(watched.filter((w) => !gone.has(w.node)))
    setTicked(new Set())
    for (const n of gone) seen.current.delete(n)
  }
  const flip = (set: Set<string>, n: string) => {
    const s = new Set(set)
    if (!s.delete(n)) s.add(n)
    return s
  }
  const often = (n: string) => {
    const s = seen.current.get(n)
    if (!s || !live.data) return ''
    const span = Date.now() - s.since
    return s.changes ? `every ${speed(Math.max(every, Math.round(span / s.changes / 100) * 100))}` : span > 5000 ? `none in ${ago(span)}` : '…'
  }
  const k = status.data?.kairox
  return (
    <>
      <PageHeader title="Live view" help="live" sub="Values straight from the server. Watching does not record anything.">
        {pick}
        <Select aria-label="How often to read" style={{ width: 130 }} value={every} onChange={(e) => setEvery(Number(e.target.value))}>
          {[500, 1000, 2000, 5000, 10_000].map((m) => (
            <option key={m} value={m}>{`Every ${speed(m)}`}</option>
          ))}
        </Select>
        <button type="button" className="btn btn-outline-secondary" onClick={() => setPaused(!paused)}>
          {paused ? <IconPlayerPlay size={17} /> : <IconPlayerPause size={17} />} {paused ? 'Go on' : 'Pause'}
        </button>
        <button type="button" className="btn btn-outline-secondary" disabled={!nodes.length || live.isFetching} onClick={() => void live.refetch()}>
          <IconRefresh size={17} /> Read now
        </button>
        <button type="button" className="btn btn-primary" onClick={() => setAdding(true)}>
          <IconPlus size={17} /> Watch
        </button>
      </PageHeader>
      <Problem error={live.error} />
      {nodes.length === 0 ? (
        <section className="kx-panel kx-glass flex-fill">
          <Empty title="Nothing to watch yet">
            <div>
              Press Watch to add variables that are recorded or a node id you know{admin && <>, or press the pulse icon beside a variable on <Link to="/pick">Pick variables</Link></>}.
            </div>
          </Empty>
        </section>
      ) : (
        <div className="op-live">
          <section className="kx-panel kx-glass">
            {data[0].length > 1 ? <TimeChart data={data} series={series} fitY /> : <Empty title="Collecting…" />}
          </section>
          <section className="kx-panel kx-glass">
            <div className="op-bar">
              <span className="kx-sub">
                {count(nodes.length)} of {MAX_WATCHED} watched.{' '}
                {k?.url
                  ? `KairoX took the last reading ${k.state.last_ok_ms ? `${ago((status.data?.now_ms ?? 0) - k.state.last_ok_ms)} ago` : 'never'}, ${count(k.waiting)} wait on disk.`
                  : 'KairoX is not set yet.'}
              </span>
              <span className="me-auto" />
              {ticked.size > 0 && (
                <>
                  {admin && <AddToGroup conn={conn} groups={groups} items={watched.filter((w) => ticked.has(w.node) && !known.has(w.node))} onDone={() => setTicked(new Set())} />}
                  <button type="button" className="btn btn-outline-secondary btn-sm" onClick={() => drop(ticked)}>
                    Stop watching {ticked.size}
                  </button>
                </>
              )}
            </div>
            <div className="kx-table-wrap">
              <table className="table op-table m-0">
                <thead>
                  <tr>
                    <th style={{ width: 36 }}>
                      <input
                        type="checkbox"
                        className="form-check-input m-0"
                        aria-label="Tick all"
                        checked={ticked.size === nodes.length}
                        onChange={() => setTicked(ticked.size === nodes.length ? new Set() : new Set(nodes))}
                      />
                    </th>
                    <th style={{ width: 66 }}>Chart</th>
                    <th>Variable</th>
                    <th style={{ width: 170 }}>Value</th>
                    <th style={{ width: 90 }}>Type</th>
                    <th style={{ width: 110 }}>Quality</th>
                    <th style={{ width: 120 }}>Device time</th>
                    <th style={{ width: 120 }}>Server time</th>
                    <th style={{ width: 120 }}>Changes</th>
                    <th style={{ width: 90 }} />
                  </tr>
                </thead>
                <tbody>
                  {watched.map((w) => {
                    const l: Live | undefined = byNode.get(w.node)
                    return (
                      <tr key={w.node}>
                        <td>
                          <input type="checkbox" className="form-check-input m-0" aria-label={`Tick ${w.path.join('.')}`} checked={ticked.has(w.node)} onChange={() => setTicked(flip(ticked, w.node))} />
                        </td>
                        <td>
                          <input
                            type="checkbox"
                            className="form-check-input m-0"
                            aria-label={`Chart ${w.path.join('.')}`}
                            checked={lines.includes(w.node)}
                            onChange={() => setCharted(lines.includes(w.node) ? lines.filter((n) => n !== w.node) : [...lines, w.node].slice(-8))}
                          />
                        </td>
                        <td title={w.node}>
                          <div className="text-truncate">{w.path.join(' / ')}</div>
                          {l?.problem && <div className="op-warn">{l.problem}</div>}
                        </td>
                        <td className="kx-num text-truncate" title={show(l?.value)}>
                          <strong>{show(l?.value)}</strong>
                        </td>
                        <td>{l?.type}</td>
                        <td>
                          <QualityBadge quality={l?.quality} />
                        </td>
                        <td className="kx-num">{clock(l?.source_ts)}</td>
                        <td className="kx-num">{clock(l?.server_ts)}</td>
                        <td className="kx-sub">{often(w.node)}</td>
                        <td>
                          <span className="d-flex align-items-center justify-content-end gap-1">
                            {known.has(w.node) && (
                              <span className="kx-badge" title="This variable is being recorded">
                                rec
                              </span>
                            )}
                            <button type="button" className="kx-icon-btn plain op-mini" aria-label={`Stop watching ${w.path.join('.')}`} onClick={() => drop(new Set([w.node]))}>
                              <IconX size={15} />
                            </button>
                          </span>
                        </td>
                      </tr>
                    )
                  })}
                </tbody>
              </table>
            </div>
          </section>
        </div>
      )}
      {adding && <Add conn={conn} watched={watched} setWatched={setWatched} onClose={() => setAdding(false)} />}
    </>
  )
}

function AddToGroup({ conn, groups, items, onDone }: { conn: Connection; groups: Group[]; items: Watched[]; onDone: () => void }) {
  const refresh = useRefresh()
  const go = useMutation({
    mutationFn: (group: string) => api.record(conn.id, { items, group, tags: {} }),
    onSuccess: () => {
      refresh()
      onDone()
    },
  })
  if (!items.length) return null
  return (
    <>
      <Problem error={go.error} />
      <Select size="sm" aria-label="Record in a speed group" style={{ width: 210 }} value="" disabled={go.isPending} onChange={(e) => go.mutate(e.target.value)}>
        <option value="" disabled>{`Record ${items.length} in group…`}</option>
        {groups.map((g) => (
          <option key={g.id} value={g.id}>{`${g.name}, ${speed(g.speed_ms)}`}</option>
        ))}
      </Select>
    </>
  )
}

function Add({ conn, watched, setWatched, onClose }: { conn: Connection; watched: Watched[]; setWatched: (w: Watched[]) => void; onClose: () => void }) {
  const [search, setSearch] = useState('')
  const settled = useSettled(search.trim())
  const list = useQuery({ queryKey: ['watch-search', conn.id, settled], queryFn: () => api.variables(conn.id, { search: settled }, 0, 50) })
  const has = new Set(watched.map((w) => w.node))
  const full = watched.length >= MAX_WATCHED
  const isNode = /^(ns=\d+;)?[isgb]=.+/.test(search.trim())
  const add = (w: Watched) => setWatched(has.has(w.node) ? watched.filter((x) => x.node !== w.node) : [...watched, w])
  return (
    <Dialog
      wide
      title="Watch variables"
      onClose={onClose}
      foot={
        <button type="button" className="btn btn-primary" onClick={onClose}>
          Done
        </button>
      }
    >
      <Field label="Search recorded variables, or type a node id" id="op-watch">
        <input id="op-watch" className="form-control" placeholder="FIC101 or ns=2;s=FIC101.PV" value={search} onChange={(e) => setSearch(e.target.value)} />
      </Field>
      {full && <Problem>{MAX_WATCHED} variables are watched, which is the most at once.</Problem>}
      <Problem error={list.error} />
      <div className="op-list">
        {isNode && !has.has(search.trim()) && (
          <button type="button" className="op-choice" disabled={full} onClick={() => add({ node: search.trim(), path: [search.trim()] })}>
            <strong>Watch the node {search.trim()}</strong>
          </button>
        )}
        {list.data?.rows.map((r: Row) => (
          <button key={r.node} type="button" className={`op-choice row${has.has(r.node) ? ' on' : ''}`} disabled={full && !has.has(r.node)} onClick={() => add({ node: r.node, path: r.path })}>
            <span className="text-truncate me-auto">{r.path.join(' / ')}</span>
            {has.has(r.node) && <span className="kx-badge">watched</span>}
          </button>
        ))}
        {list.data?.matching === 0 && !isNode && <div className="kx-sub">No recorded variable matches.</div>}
      </div>
    </Dialog>
  )
}
