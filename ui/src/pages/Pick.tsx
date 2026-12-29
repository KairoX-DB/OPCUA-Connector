import { IconActivityHeartbeat, IconCheck, IconChevronDown, IconChevronRight, IconCircleFilled, IconFolder, IconX } from '@tabler/icons-react'
import { useMutation, useQueries, useQuery } from '@tanstack/react-query'
import { useMemo, useState } from 'react'
import { Link, useNavigate } from 'react-router'
import { api, PATH_SEP, type Child, type Connection, type Group, type Live, type RecordedNodes, type ScanState } from '../api.ts'
import Select from '../components/Select.tsx'
import { Empty, Field, PageHeader, Problem, QualityBadge, ServerSelect, WithServer } from '../components/ui.tsx'
import { clock, count, parseTags, show, speed } from '../format.ts'
import { MAX_WATCHED, useRefresh, useSettled, useStatus, useWatched } from '../hooks.ts'
import { One, Remove } from './Recorded.tsx'

interface Ticked {
  node: string
  path: string[]
  variable: boolean
  /** The search in a folder. */
  job?: string
  problem?: string
}
type Picks = Map<string, Ticked>
/** What is recorded, for the ticks in the tree. */
interface Known {
  nodes: Set<string>
  folders: RecordedNodes['folders']
}
/** The Objects folder: everything on the server. */
const ROOT = 'i=85'

export default function Pick() {
  return (
    <WithServer title="Pick variables" help="pick">
      {({ conn, all, setId, settings }) => (
        <>
          <PageHeader title="Pick variables" help="pick" sub="Tick variables, folders or the whole server, then record them.">
            <ServerSelect all={all} conn={conn} setId={setId} />
          </PageHeader>
          <Picker key={conn.id} conn={conn} groups={settings?.groups ?? []} />
        </>
      )}
    </WithServer>
  )
}

function Picker({ conn, groups }: { conn: Connection; groups: Group[] }) {
  const [picks, setPicks] = useState<Picks>(new Map())
  const status = useStatus()
  const st = status.data?.connections.find((c) => c.id === conn.id)?.status
  const recorded = useQuery({ queryKey: ['recorded', conn.id], queryFn: () => api.recorded(conn.id) })
  const known = useMemo<Known>(() => ({ nodes: new Set(recorded.data?.nodes), folders: recorded.data?.folders ?? {} }), [recorded.data])
  const [chosen, setChosen] = useState<string | null>(null)
  const up = st?.state === 'connected'

  const toggle = async (t: Ticked) => {
    setChosen(null)
    if (picks.has(t.node)) {
      setPicks((p) => {
        const n = new Map(p)
        n.delete(t.node)
        return n
      })
      return
    }
    setPicks((p) => {
      // What is inside a ticked folder comes with it.
      const n = new Map([...p].filter(([, o]) => !(!t.variable && t.path.every((s, i) => o.path[i] === s))))
      return n.set(t.node, t)
    })
    if (t.variable) return
    const add = (more: Partial<Ticked>) => setPicks((p) => (p.has(t.node) ? new Map(p).set(t.node, { ...t, ...more }) : p))
    try {
      add({ job: (await api.scan(conn.id, t.node, t.path)).job })
    } catch (e) {
      add({ problem: (e as Error).message })
    }
  }

  if (st && !up)
    return (
      <section className="kx-panel kx-glass flex-fill">
        <Empty title={`${conn.name} is not connected`}>
          <div>{st.problem}</div>
          <Link to={`/servers?id=${conn.id}`}>Open the server’s page</Link>
        </Empty>
      </section>
    )
  return (
    <div className="op-pick">
      <section className="kx-panel kx-glass">
        <div className="op-scroll" role="tree" aria-label="Variables on the server">
          {up && <Branch conn={conn} node={ROOT} name={`Everything on ${conn.name}`} path={[]} depth={0} first picks={picks} known={known} toggle={toggle} covered={false} chosen={chosen} choose={setChosen} />}
        </div>
      </section>
      {chosen && <Details key={chosen} conn={conn} node={chosen} groups={groups} ticked={picks.size} onClose={() => setChosen(null)} />}
      <Basket hidden={!!chosen} conn={conn} groups={groups} picks={picks} clear={() => setPicks(new Map())} />
    </div>
  )
}

interface BranchProps {
  conn: Connection
  node: string
  name: string
  path: string[]
  depth: number
  first?: boolean
  picks: Picks
  known: Known
  toggle: (t: Ticked) => void
  /** A folder above is ticked. */
  covered: boolean
  /** The recorded variable whose details are shown. */
  chosen: string | null
  choose: (node: string) => void
}

/** `part`: a dash, for a folder that is recorded in part. */
const Tick = ({ on, part = false, disabled, label, title, onChange }: { on: boolean; part?: boolean; disabled: boolean; label: string; title?: string; onChange: () => void }) => (
  <input
    type="checkbox"
    className="form-check-input m-0"
    ref={(e) => {
      if (e) e.indeterminate = part && !on
    }}
    checked={on}
    disabled={disabled}
    aria-label={label}
    title={title}
    onChange={onChange}
  />
)

function Branch(p: BranchProps) {
  const { conn, node, name, path, depth, picks, known, toggle, chosen, choose } = p
  const [open, setOpen] = useState(!!p.first)
  const [shown, setShown] = useState(200)
  const kids = useQuery({
    queryKey: ['browse', conn.id, node],
    queryFn: () => api.browse(conn.id, node),
    enabled: open,
    staleTime: 60_000,
  })
  const vars = useMemo(() => (kids.data ?? []).slice(0, shown).filter((k) => k.variable).map((k) => k.node).slice(0, 200), [kids.data, shown])
  const live = useQuery({
    queryKey: ['tree-values', conn.id, node, vars],
    queryFn: () => api.read(conn.id, vars),
    enabled: open && vars.length > 0,
    refetchInterval: 3000,
  })
  const values = useMemo(() => new Map(live.data?.map((l) => [l.node, l])), [live.data])
  const on = picks.has(node)
  const inside = known.folders[path.join(PATH_SEP)] ?? 0
  const all = useQuery({
    queryKey: ['all-recorded', conn.id, node],
    queryFn: () => api.allRecorded(conn.id, node),
    enabled: inside > 0,
    staleTime: 300_000,
  })
  const full = inside > 0 && all.data?.all === true
  const pad = { paddingLeft: 6 + depth * 18 }
  return (
    <>
      <div className="kx-tree-row" style={pad} role="treeitem" aria-expanded={open} aria-selected={on}>
        <button type="button" className="kx-tree-toggle" onClick={() => setOpen(!open)} aria-label={open ? `Close ${name}` : `Open ${name}`}>
          {open ? <IconChevronDown size={15} /> : <IconChevronRight size={15} />}
        </button>
        <Tick
          on={on || p.covered || full}
          part={inside > 0}
          disabled={p.covered}
          label={`Tick ${name}`}
          title={full ? 'Everything here is recorded. Click to look for new variables later.' : inside > 0 ? 'Recorded in part. Click to record the rest.' : undefined}
          onChange={() => toggle({ node, path, variable: false })} />
        <IconFolder size={16} className="op-dim" aria-hidden="true" />
        <button type="button" className="kx-tree-name" onClick={() => setOpen(!open)}>
          {name}
        </button>
        {inside > 0 && <span className="kx-badge">{count(inside)} recorded</span>}
      </div>
      {open && kids.isLoading && (
        <div className="kx-sub" style={{ paddingLeft: 48 + depth * 18 }}>
          Reading…
        </div>
      )}
      {open && kids.error && <Problem error={kids.error} />}
      {open && kids.data?.length === 0 && (
        <div className="kx-sub" style={{ paddingLeft: 48 + depth * 18 }}>
          Empty
        </div>
      )}
      {open &&
        kids.data
          ?.slice(0, shown)
          .map((k) =>
            k.variable ? (
              <Leaf key={k.node} kid={k} live={values.get(k.node)} path={[...path, k.name]} depth={depth + 1} on={picks.has(k.node)} covered={on || p.covered} recorded={known.nodes.has(k.node)} toggle={toggle} conn={conn} chosen={chosen === k.node} choose={choose} />
            ) : (
              <Branch key={k.node} conn={conn} node={k.node} name={k.name} path={[...path, k.name]} depth={depth + 1} picks={picks} known={known} toggle={toggle} covered={on || p.covered} chosen={chosen} choose={choose} />
            ),
          )}
      {open && (kids.data?.length ?? 0) > shown && (
        <button type="button" className="btn btn-outline-secondary btn-sm m-2" onClick={() => setShown(shown + 500)}>
          Show more, {count(kids.data!.length - shown)} left
        </button>
      )}
    </>
  )
}

function Leaf({ kid, live, path, depth, on, covered, recorded, toggle, conn, chosen, choose }: { kid: Child; live?: Live; path: string[]; depth: number; on: boolean; covered: boolean; recorded: boolean; toggle: (t: Ticked) => void; conn: Connection; chosen: boolean; choose: (node: string) => void }) {
  const [watched, setWatched] = useWatched(conn.id)
  const isWatched = watched.some((w) => w.node === kid.node)
  return (
    <div className={`kx-tree-row${chosen ? ' active' : ''}`} style={{ paddingLeft: 6 + depth * 18 }} role="treeitem" aria-selected={on || chosen} title={kid.node}>
      <span className="kx-tree-toggle" />
      <Tick on={on || covered || recorded} disabled={covered || recorded} label={`Tick ${kid.name}`} onChange={() => toggle({ node: kid.node, path, variable: true })} />
      <IconCircleFilled size={8} className="op-dim" style={{ margin: '0 4px' }} aria-hidden="true" />
      <button type="button" className="kx-tree-name" disabled={covered && !recorded} onClick={() => (recorded ? choose(kid.node) : toggle({ node: kid.node, path, variable: true }))}>
        {kid.name}
      </button>
      {recorded && <span className="kx-badge">recorded</span>}
      <span className={`op-value kx-num${live && live.quality !== 'good' ? ' op-bad' : ''}`} title={live?.problem ?? ''}>
        {live ? (live.problem && live.value === null ? live.quality : show(live.value)) : ''}
      </span>
      <button
        type="button"
        className={`kx-icon-btn plain op-mini${isWatched ? ' on' : ''}`}
        disabled={!isWatched && watched.length >= MAX_WATCHED}
        aria-label={isWatched ? `Take ${kid.name} off the live view` : `Watch ${kid.name} in the live view`}
        title={isWatched ? 'On the live view' : 'Watch in the live view'}
        onClick={() => {
          // Another row may have changed the list since.
          const now = JSON.parse(localStorage.getItem(`kairox-opcua-live-${conn.id}`) ?? '[]') as typeof watched
          setWatched(isWatched ? now.filter((w) => w.node !== kid.node) : [...now, { node: kid.node, path }])
        }}
      >
        <IconActivityHeartbeat size={15} />
      </button>
    </div>
  )
}

/** How a recorded variable is stored: its metric, tags and speed. */
function Details({ conn, node, groups, ticked, onClose }: { conn: Connection; node: string; groups: Group[]; ticked: number; onClose: () => void }) {
  const [open, setOpen] = useState<'edit' | 'remove' | null>(null)
  const { data: row, error } = useQuery({ queryKey: ['variable', conn.id, node], queryFn: () => api.variable(conn.id, node), refetchInterval: 3000 })
  const group = groups.find((g) => g.id === row?.group)
  return (
    <section className="kx-panel kx-glass" aria-label="Recorded variable">
      <div className="d-flex align-items-center gap-2">
        <h2 className="kx-panel-title me-auto text-truncate">{row?.path.at(-1) ?? 'Recorded variable'}</h2>
        {row && <span className="kx-badge">{row.enabled ? 'recorded' : 'paused'}</span>}
        <button type="button" className="kx-icon-btn plain" aria-label="Close the details" onClick={onClose}>
          <IconX size={17} />
        </button>
      </div>
      <Problem error={error} />
      {row === null && <Empty title="No longer recorded" />}
      {row && (
        <>
          <div className="op-scroll">
            <dl className="op-facts">
              <dt>Metric in KairoX</dt>
              <dd className="op-mono">{row.metric}</dd>
              <dt>Tags</dt>
              <dd className="op-chips">
                {Object.entries(row.tags).map(([k, v]) => (
                  <span key={k} className="kx-badge">
                    {k}={v}
                  </span>
                ))}
              </dd>
              <dt>Last stored value</dt>
              <dd className="d-flex align-items-center gap-2 kx-num">
                {row.last && row.last.ts !== null ? (
                  <>
                    <strong>{show(row.last.value)}</strong> <QualityBadge quality={row.last.quality} /> <span className="kx-sub">{clock(row.last.ts)}</span>
                  </>
                ) : (
                  'nothing yet'
                )}
              </dd>
              <dt>Speed group</dt>
              <dd>{group ? `${group.name}, ${speed(group.speed_ms)}` : row.group}</dd>
              <dt>Place on the server</dt>
              <dd>{row.path.join(' / ')}</dd>
            </dl>
            {row.last?.problem && <Problem>{row.last.problem}</Problem>}
          </div>
          <div className="d-flex gap-2">
            {ticked > 0 && (
              <button type="button" className="btn btn-outline-secondary" onClick={onClose}>
                Back to {count(ticked)} ticked
              </button>
            )}
            <button type="button" className="btn btn-outline-secondary ms-auto" onClick={() => setOpen('remove')}>
              Stop recording
            </button>
            <button type="button" className="btn btn-primary" onClick={() => setOpen('edit')}>
              Change
            </button>
          </div>
          {open === 'edit' && <One conn={conn} row={row} groups={groups} onClose={() => setOpen(null)} />}
          {open === 'remove' && <Remove conn={conn} n={1} target={{ nodes: [node] }} onClose={() => setOpen(null)} onDone={onClose} />}
        </>
      )}
    </section>
  )
}

function Basket({ hidden, conn, groups, picks, clear }: { hidden: boolean; conn: Connection; groups: Group[]; picks: Picks; clear: () => void }) {
  const refresh = useRefresh()
  const navigate = useNavigate()
  const [endings, setEndings] = useState('')
  const [group, setGroup] = useState('')
  const [tags, setTags] = useState('')
  const [watch, setWatch] = useState<'ask' | 'auto' | 'no'>('ask')
  const settled = useSettled(endings)
  const all = [...picks.values()]
  const single = all.filter((t) => t.variable)
  const folders = all.filter((t) => !t.variable)
  const scans = useQueries({
    queries: folders.map((f) => ({
      queryKey: ['scan', f.job, settled],
      queryFn: () => api.scanState(f.job!, settled),
      enabled: !!f.job,
      retry: false,
      refetchInterval: (q: { state: { data?: ScanState; error: unknown } }) => (q.state.data?.done || q.state.error ? false : 700),
    })),
  })
  const busy = folders.some((f, i) => !f.problem && !scans[i]?.data?.done && !scans[i]?.error)
  const sum = (k: 'found' | 'matching' | 'new' | 'unsupported') => scans.reduce((n, s) => n + (s.data?.[k] ?? 0), 0)
  const problems = [...folders.map((f) => f.problem), ...scans.map((s) => s.error?.message)].filter((p): p is string => !!p)
  const kinds = new Map<string, number>()
  for (const s of scans) for (const [k, n] of s.data?.endings ?? []) kinds.set(k, (kinds.get(k) ?? 0) + n)
  const chosen = endings.split(',').map((e) => e.trim()).filter(Boolean)
  const flip = (k: string) => {
    const has = chosen.some((c) => c.toLowerCase() === k.toLowerCase())
    setEndings((has ? chosen.filter((c) => c.toLowerCase() !== k.toLowerCase()) : [...chosen, k]).join(', '))
  }
  const names = scans.flatMap((s) => s.data?.names ?? [])
  const total = sum('new') + single.length
  const g = group || groups.find((x) => x.id === 'normal')?.id || groups[0]?.id || ''

  const go = useMutation({
    mutationFn: async () => {
      const t = parseTags(tags)
      if (t.problem) throw new Error(t.problem)
      let added = 0
      if (single.length) added += (await api.record(conn.id, { items: single.map(({ node, path }) => ({ node, path })), group: g, tags: t.tags })).added
      for (const f of folders) {
        const w = watch === 'no' ? null : watch === 'auto'
        added += (await api.recordScan(f.job!, { endings, group: g, tags: t.tags, watch: w })).added
      }
      return added
    },
    onSuccess: () => {
      clear()
      refresh()
    },
  })

  return (
    <section className={`kx-panel kx-glass${hidden ? ' d-none' : ''}`}>
      <h2 className="kx-panel-title">Record</h2>
      {all.length === 0 ? (
        go.data !== undefined ? (
          <Empty title={`${count(go.data)} variables are being recorded now`}>
            <button type="button" className="btn btn-primary" onClick={() => void navigate('/recorded')}>
              <IconCheck size={17} /> See them
            </button>
          </Empty>
        ) : (
          <Empty title="Nothing ticked yet">
            <div>Tick a folder to record everything in it, or open it and tick single variables. Click a recorded variable to see its metric and tags.</div>
          </Empty>
        )
      ) : (
        <>
          <div className="op-scroll">
            <div className="op-chips">
              {all.slice(0, 30).map((t) => (
                <span key={t.node} className="kx-badge">
                  {t.path.join(' / ') || 'Whole server'}
                </span>
              ))}
              {all.length > 30 && <span className="kx-badge">and {all.length - 30} more</span>}
            </div>
            {problems.map((p) => (
              <Problem key={p}>{p}</Problem>
            ))}
            {folders.length > 0 && (
              <>
                <div className="kx-chip op-found" aria-live="polite">
                  {busy ? (
                    <>Searching the folders, {count(sum('found'))} variables so far…</>
                  ) : (
                    <>
                      <strong>{count(sum('matching'))}</strong> of {count(sum('found'))} variables match, <strong>{count(sum('new'))}</strong> are not recorded yet.
                      {sum('unsupported') > 0 && <> {count(sum('unsupported'))} more hold lists or structures, which can’t be recorded.</>}
                      {scans.some((s) => s.data?.truncated) && <> The search stopped at 200,000: tick smaller folders.</>}
                    </>
                  )}
                </div>
                <Field label="Only these endings" help="endings" id="op-endings">
                  <input id="op-endings" className="form-control" placeholder="empty records everything, or PV, SP, OP" value={endings} onChange={(e) => setEndings(e.target.value)} />
                  {kinds.size > 0 && (
                    <div className="op-chips mt-2">
                      {[...kinds]
                        .sort((a, b) => b[1] - a[1])
                        .slice(0, 16)
                        .map(([k, n]) => (
                          <button key={k} type="button" className={`op-kind${chosen.some((c) => c.toLowerCase() === k.toLowerCase()) ? ' on' : ''}`} onClick={() => flip(k)}>
                            {k} <small>{count(n)}</small>
                          </button>
                        ))}
                    </div>
                  )}
                </Field>
              </>
            )}
            <div className="op-two">
              <Field label="Speed group" help="groups">
                <Select aria-label="Speed group" value={g} onChange={(e) => setGroup(e.target.value)}>
                  {groups.map((x) => (
                    <option key={x.id} value={x.id}>{`${x.name}, ${speed(x.speed_ms)}`}</option>
                  ))}
                </Select>
              </Field>
              {folders.length > 0 && (
                <Field label="New variables later" help="watch">
                  <Select aria-label="New variables later" value={watch} onChange={(e) => setWatch(e.target.value as typeof watch)}>
                    <option value="ask">Ask me first</option>
                    <option value="auto">Record at once</option>
                    <option value="no">Don’t look for them</option>
                  </Select>
                </Field>
              )}
            </div>
            <Field label="Your own tags" help="tags" id="op-own-tags">
              <input id="op-own-tags" className="form-control" placeholder="optional: area=boiler" value={tags} onChange={(e) => setTags(e.target.value)} />
            </Field>
            {names.length > 0 && (
              <Field label="Names in KairoX" help="metric">
                <div className="op-names">
                  {names.slice(0, 100).map((n) => (
                    <div key={n.node} className="op-mono text-truncate" title={n.metric}>
                      {n.metric}
                    </div>
                  ))}
                  {sum('new') > Math.min(100, names.length) && <div className="kx-sub">and {count(sum('new') - Math.min(100, names.length))} more</div>}
                </div>
              </Field>
            )}
          </div>
          <Problem error={go.error} />
          <div className="d-flex gap-2">
            <button type="button" className="btn btn-outline-secondary" onClick={clear}>
              Clear
            </button>
            <button type="button" className="btn btn-primary flex-fill" disabled={busy || go.isPending || (total === 0 && (watch === 'no' || !folders.length)) || problems.length > 0 || settled !== endings} onClick={() => go.mutate()}>
              {go.isPending ? 'Saving…' : total === 0 && folders.length > 0 && watch !== 'no' ? 'Look for new variables here' : `Record ${count(total)} variables`}
            </button>
          </div>
        </>
      )}
    </section>
  )
}
