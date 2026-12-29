import { IconChevronLeft, IconChevronRight, IconDownload, IconPencil, IconSearch, IconUpload } from '@tabler/icons-react'
import { keepPreviousData, useMutation, useQuery } from '@tanstack/react-query'
import { useState } from 'react'
import { useSearchParams } from 'react-router'
import { api, type Connection, type Edit, type Filter, type Group, type Import, type Row } from '../api.ts'
import Select from '../components/Select.tsx'
import { Confirm, Dialog, Empty, Field, PageHeader, Problem, QualityBadge, ServerSelect, WithServer } from '../components/ui.tsx'
import { clock, count, parseTags, show, speed, tagText } from '../format.ts'
import { useIsAdmin, useRefresh, useSettled } from '../hooks.ts'

const PAGE = 100

export default function Recorded() {
  return (
    <WithServer title="Recorded variables" help="recorded">
      {(s) => <List key={s.conn.id} conn={s.conn} groups={s.settings?.groups ?? []} pick={<ServerSelect {...s} />} />}
    </WithServer>
  )
}

function List({ conn, groups, pick }: { conn: Connection; groups: Group[]; pick: React.ReactNode }) {
  const admin = useIsAdmin()
  const [params] = useSearchParams()
  const [search, setSearch] = useState('')
  const [group, setGroup] = useState('')
  const [problems, setProblems] = useState(params.has('problems'))
  const [offset, setOffset] = useState(0)
  const [ticked, setTicked] = useState<Set<string>>(new Set())
  const [everything, setEverything] = useState(false)
  const [open, setOpen] = useState<'edit' | 'remove' | 'import' | 'new' | Row | null>(null)
  const settled = useSettled(search)
  const filter: Filter = { search: settled, group, problems }
  const list = useQuery({
    queryKey: ['variables', conn.id, settled, group, problems, offset],
    queryFn: () => api.variables(conn.id, filter, offset, PAGE),
    refetchInterval: 3000,
    placeholderData: keepPreviousData,
  })
  const pending = useQuery({ queryKey: ['pending', conn.id], queryFn: () => api.pending(conn.id), refetchInterval: 30_000 })
  const d = list.data
  const rows = d?.rows ?? []
  const n = everything ? (d?.matching ?? 0) : ticked.size
  const target: Filter = everything ? filter : { nodes: [...ticked] }
  const reset = () => {
    setTicked(new Set())
    setEverything(false)
  }
  const change = <T,>(set: (v: T) => void) => (v: T) => {
    set(v)
    setOffset(0)
    reset()
  }
  const done = () => {
    setOpen(null)
    reset()
  }
  const pageTicked = rows.length > 0 && rows.every((r) => ticked.has(r.node))
  const groupName = (id: string) => groups.find((g) => g.id === id)?.name ?? id
  return (
    <>
      <PageHeader title="Recorded variables" help="recorded" sub={d && `${count(d.total)} from ${conn.name}`}>
        {pick}
        {!!pending.data?.total && (
          <button type="button" className="btn btn-primary" onClick={() => setOpen('new')}>
            {count(pending.data.total)} new variables
          </button>
        )}
        <a className="btn btn-outline-secondary" href={`/api/connections/${conn.id}/export.csv`} download={`${conn.name}-variables.csv`}>
          <IconDownload size={17} /> Export CSV
        </a>
        {admin && (
          <button type="button" className="btn btn-outline-secondary" onClick={() => setOpen('import')}>
            <IconUpload size={17} /> Import CSV
          </button>
        )}
      </PageHeader>
      <section className="kx-panel kx-glass flex-fill">
        <div className="op-bar">
          <div className="op-search">
            <IconSearch size={16} aria-hidden="true" />
            <input className="form-control" placeholder="Search names, nodes and tags" aria-label="Search" value={search} onChange={(e) => change(setSearch)(e.target.value)} />
          </div>
          <Select aria-label="Speed group" style={{ width: 170 }} value={group} onChange={(e) => change(setGroup)(e.target.value)}>
            <option value="">All groups</option>
            {groups.map((g) => (
              <option key={g.id} value={g.id}>
                {g.name}
              </option>
            ))}
          </Select>
          <label className="form-check m-0">
            <input type="checkbox" className="form-check-input" checked={problems} onChange={(e) => change(setProblems)(e.target.checked)} />
            <span className="form-check-label">Only problems</span>
          </label>
          <span className="me-auto" />
          {admin && n > 0 && (
            <>
              <strong className="kx-num">{count(n)} chosen</strong>
              {!everything && d && d.matching > ticked.size && (
                <button type="button" className="btn btn-link btn-sm p-0" onClick={() => setEverything(true)}>
                  All {count(d.matching)} that match
                </button>
              )}
              <button type="button" className="btn btn-primary btn-sm" onClick={() => setOpen('edit')}>
                Change
              </button>
              <button type="button" className="btn btn-outline-secondary btn-sm" onClick={() => setOpen('remove')}>
                Stop recording
              </button>
              <button type="button" className="btn btn-outline-secondary btn-sm" onClick={reset}>
                Clear
              </button>
            </>
          )}
        </div>
        <Problem error={list.error} />
        <div className="kx-table-wrap">
          <table className="table op-table m-0">
            <thead>
              <tr>
                {admin && (
                  <th style={{ width: 36 }}>
                    <input
                      type="checkbox"
                      className="form-check-input m-0"
                      aria-label="Tick this page"
                      checked={everything || pageTicked}
                      disabled={everything}
                      onChange={() => {
                        const s = new Set(ticked)
                        for (const r of rows) if (pageTicked) s.delete(r.node)
                          else s.add(r.node)
                        setTicked(s)
                      }}
                    />
                  </th>
                )}
                <th>Metric</th>
                <th style={{ width: 170 }}>Last stored value</th>
                <th style={{ width: 110 }}>Quality</th>
                <th style={{ width: 120 }}>Time</th>
                <th style={{ width: 110 }}>Group</th>
                <th style={{ width: '22%' }}>Tags</th>
                {admin && <th style={{ width: 44 }} />}
              </tr>
            </thead>
            <tbody>
              {rows.map((r) => (
                <tr key={r.node} className={r.enabled ? '' : 'op-off'}>
                  {admin && (
                    <td>
                      <input
                        type="checkbox"
                        className="form-check-input m-0"
                        aria-label={`Tick ${r.metric}`}
                        checked={everything || ticked.has(r.node)}
                        disabled={everything}
                        onChange={() => {
                          const s = new Set(ticked)
                          if (!s.delete(r.node)) s.add(r.node)
                          setTicked(s)
                        }}
                      />
                    </td>
                  )}
                  <td title={`${r.metric}\n${r.node}`}>
                    <div className="op-mono text-truncate">{r.metric}</div>
                    {r.last?.problem && <div className="op-warn">{r.last.problem}</div>}
                  </td>
                  <td className="kx-num text-truncate" title={show(r.last?.value)}>
                    {show(r.last?.value)}
                  </td>
                  <td>{r.enabled ? <QualityBadge quality={r.last?.quality} /> : 'paused'}</td>
                  <td className="kx-num">{clock(r.last?.ts)}</td>
                  <td>{groupName(r.group)}</td>
                  <td className="kx-sub text-truncate" title={tagText(r.tags)}>
                    {tagText(r.tags)}
                  </td>
                  {admin && (
                    <td>
                      <button type="button" className="kx-icon-btn plain op-mini" aria-label={`Edit ${r.metric}`} onClick={() => setOpen(r)}>
                        <IconPencil size={15} />
                      </button>
                    </td>
                  )}
                </tr>
              ))}
            </tbody>
          </table>
          {d && rows.length === 0 && <Empty title={d.total ? 'Nothing matches' : 'Nothing is recorded yet'} />}
        </div>
        {d && d.matching > PAGE && (
          <div className="d-flex align-items-center gap-2 justify-content-end">
            <span className="kx-sub kx-num">
              {count(offset + 1)} to {count(Math.min(offset + PAGE, d.matching))} of {count(d.matching)}
            </span>
            <button type="button" className="kx-icon-btn" aria-label="Previous page" disabled={offset === 0} onClick={() => setOffset(Math.max(0, offset - PAGE))}>
              <IconChevronLeft size={17} />
            </button>
            <button type="button" className="kx-icon-btn" aria-label="Next page" disabled={offset + PAGE >= d.matching} onClick={() => setOffset(offset + PAGE)}>
              <IconChevronRight size={17} />
            </button>
          </div>
        )}
      </section>
      {open === 'edit' && <Change conn={conn} groups={groups} n={n} target={target} onClose={() => setOpen(null)} onDone={done} />}
      {open === 'remove' && <Remove conn={conn} n={n} target={target} onClose={() => setOpen(null)} onDone={done} />}
      {open === 'import' && <ImportCsv conn={conn} onClose={() => setOpen(null)} />}
      {open === 'new' && <NewOnes conn={conn} admin={admin} onClose={() => setOpen(null)} />}
      {open && typeof open === 'object' && <One conn={conn} row={open} groups={groups} onClose={() => setOpen(null)} />}
    </>
  )
}

function useEdit(conn: Connection, onDone: () => void) {
  const refresh = useRefresh()
  return useMutation({
    mutationFn: ({ target, change }: { target: Filter; change: Edit }) => api.edit(conn.id, target, change),
    onSuccess: () => {
      refresh()
      onDone()
    },
  })
}

const Buttons = ({ onClose, action, disabled }: { onClose: () => void; action: string; disabled?: boolean }) => (
  <>
    <button type="button" className="btn btn-outline-secondary" onClick={onClose}>
      Cancel
    </button>
    <button type="submit" form="op-form" className="btn btn-primary" disabled={disabled}>
      {action}
    </button>
  </>
)

/** Change many at once. Whatever is left alone stays as it is. */
function Change({ conn, groups, n, target, onClose, onDone }: { conn: Connection; groups: Group[]; n: number; target: Filter; onClose: () => void; onDone: () => void }) {
  const edit = useEdit(conn, onDone)
  const [group, setGroup] = useState('')
  const [enabled, setEnabled] = useState('')
  const [tags, setTags] = useState('')
  const [drop, setDrop] = useState('')
  const [rename, setRename] = useState(false)
  const [bad, setBad] = useState('')
  return (
    <Dialog title={`Change ${count(n)} variables`} onClose={onClose} foot={<Buttons onClose={onClose} action="Save" disabled={edit.isPending} />}>
      <form
        id="op-form"
        onSubmit={(e) => {
          e.preventDefault()
          const t = parseTags(tags)
          setBad(t.problem ?? '')
          if (t.problem) return
          edit.mutate({
            target,
            change: {
              ...(group ? { group } : {}),
              ...(enabled ? { enabled: enabled === 'on' } : {}),
              set_tags: t.tags,
              remove_tags: drop.split(',').map((s) => s.trim()).filter(Boolean),
              rename,
            },
          })
        }}
      >
        <div className="op-two">
          <Field label="Speed group" help="groups">
            <Select aria-label="Speed group" value={group} onChange={(e) => setGroup(e.target.value)}>
              <option value="">Leave as it is</option>
              {groups.map((g) => (
                <option key={g.id} value={g.id}>{`${g.name}, ${speed(g.speed_ms)}`}</option>
              ))}
            </Select>
          </Field>
          <Field label="Recording">
            <Select aria-label="Recording" value={enabled} onChange={(e) => setEnabled(e.target.value)}>
              <option value="">Leave as it is</option>
              <option value="on">On</option>
              <option value="off">Paused</option>
            </Select>
          </Field>
          <Field label="Add or change tags" help="tags" id="op-set">
            <input id="op-set" className="form-control" placeholder="area=boiler" value={tags} onChange={(e) => setTags(e.target.value)} />
          </Field>
          <Field label="Remove tags" id="op-drop">
            <input id="op-drop" className="form-control" placeholder="area" value={drop} onChange={(e) => setDrop(e.target.value)} />
          </Field>
        </div>
        <label className="form-check mt-3">
          <input type="checkbox" className="form-check-input" checked={rename} onChange={(e) => setRename(e.target.checked)} />
          <span className="form-check-label">Name them again from the pattern {conn.pattern}. History stays under the old names.</span>
        </label>
      </form>
      <Problem error={edit.error}>{bad}</Problem>
    </Dialog>
  )
}

export function One({ conn, row, groups, onClose }: { conn: Connection; row: Row; groups: Group[]; onClose: () => void }) {
  const edit = useEdit(conn, onClose)
  const [metric, setMetric] = useState(row.metric)
  const [group, setGroup] = useState(row.group)
  const [tags, setTags] = useState(tagText(row.own_tags))
  const [enabled, setEnabled] = useState(row.enabled)
  const [bad, setBad] = useState('')
  return (
    <Dialog title={row.path.join(' / ')} onClose={onClose} foot={<Buttons onClose={onClose} action="Save" disabled={edit.isPending} />}>
      <form
        id="op-form"
        onSubmit={(e) => {
          e.preventDefault()
          const t = parseTags(tags)
          setBad(t.problem ?? '')
          if (t.problem) return
          edit.mutate({
            target: { nodes: [row.node] },
            change: {
              group,
              enabled,
              ...(metric.trim() !== row.metric ? { metric: metric.trim() } : {}),
              set_tags: t.tags,
              remove_tags: Object.keys(row.own_tags).filter((k) => !(k in t.tags)),
            },
          })
        }}
      >
        <Field label="Metric name" help="metric" id="op-metric" hint={`Node ${row.node}`}>
          <input id="op-metric" className="form-control op-mono" value={metric} onChange={(e) => setMetric(e.target.value)} />
        </Field>
        <div className="op-two">
          <Field label="Speed group" help="groups">
            <Select aria-label="Speed group" value={group} onChange={(e) => setGroup(e.target.value)}>
              {groups.map((g) => (
                <option key={g.id} value={g.id}>{`${g.name}, ${speed(g.speed_ms)}`}</option>
              ))}
            </Select>
          </Field>
          <Field label="Its own tags" help="tags" id="op-tags" hint={`All tags: ${tagText(row.tags)}`}>
            <input id="op-tags" className="form-control" placeholder="unit=bar" value={tags} onChange={(e) => setTags(e.target.value)} />
          </Field>
        </div>
        <label className="form-check mt-3">
          <input type="checkbox" className="form-check-input" checked={enabled} onChange={(e) => setEnabled(e.target.checked)} />
          <span className="form-check-label">Record this variable</span>
        </label>
      </form>
      <Problem error={edit.error}>{bad}</Problem>
    </Dialog>
  )
}

export function Remove({ conn, n, target, onClose, onDone }: { conn: Connection; n: number; target: Filter; onClose: () => void; onDone: () => void }) {
  const refresh = useRefresh()
  const go = useMutation({
    mutationFn: () => api.remove(conn.id, target),
    onSuccess: () => {
      refresh()
      onDone()
    },
  })
  return (
    <Confirm title={`Stop recording ${count(n)} variables?`} action="Stop recording" busy={go.isPending} error={go.error} onClose={onClose} onYes={() => go.mutate()}>
      <p>They leave this list, with their names and tags. Readings already in KairoX stay there. To stop only for a while, use Change and set Recording to Paused.</p>
    </Confirm>
  )
}

function NewOnes({ conn, admin, onClose }: { conn: Connection; admin: boolean; onClose: () => void }) {
  const refresh = useRefresh()
  const list = useQuery({ queryKey: ['pending', conn.id], queryFn: () => api.pending(conn.id) })
  const go = useMutation({ mutationFn: (p: { nodes: string[] | null; record: boolean }) => api.answerPending(conn.id, p.nodes, p.record), onSettled: refresh })
  const d = list.data
  return (
    <Dialog
      wide
      title="New variables in the folders you watch"
      onClose={onClose}
      foot={
        admin && !!d?.total ? (
          <>
            <button type="button" className="btn btn-outline-secondary" disabled={go.isPending} onClick={() => go.mutate({ nodes: null, record: false })}>
              Ignore all
            </button>
            <button type="button" className="btn btn-primary" disabled={go.isPending} onClick={() => go.mutate({ nodes: null, record: true })}>
              Record all {count(d.total)}
            </button>
          </>
        ) : undefined
      }
    >
      <Problem error={go.error ?? list.error} />
      {d?.total === 0 && <Empty title="All answered" />}
      {d?.rows.map((r) => (
        <div key={r.node} className="op-folder">
          <div className="flex-fill text-truncate op-mono" title={r.node}>
            {r.metric}
          </div>
          {admin && (
            <>
              <button type="button" className="btn btn-outline-secondary btn-sm" disabled={go.isPending} onClick={() => go.mutate({ nodes: [r.node], record: false })}>
                Ignore
              </button>
              <button type="button" className="btn btn-primary btn-sm" disabled={go.isPending} onClick={() => go.mutate({ nodes: [r.node], record: true })}>
                Record
              </button>
            </>
          )}
        </div>
      ))}
    </Dialog>
  )
}

function ImportCsv({ conn, onClose }: { conn: Connection; onClose: () => void }) {
  const refresh = useRefresh()
  const [text, setText] = useState('')
  const check = useMutation({ mutationFn: (csv: string) => api.importCsv(conn.id, csv, false) })
  const apply = useMutation({
    mutationFn: () => api.importCsv(conn.id, text, true),
    onSuccess: () => {
      refresh()
      onClose()
    },
  })
  const r: Import | undefined = check.data
  return (
    <Dialog
      wide
      title="Import variables from a CSV file"
      onClose={onClose}
      foot={
        <>
          <button type="button" className="btn btn-outline-secondary" onClick={onClose}>
            Cancel
          </button>
          <button type="button" className="btn btn-primary" disabled={!r || r.added + r.changed === 0 || apply.isPending} onClick={() => apply.mutate()}>
            {apply.isPending ? 'Saving…' : 'Apply'}
          </button>
        </>
      }
    >
      <p>
        Export the list, change names, groups or tags in Excel, and choose the file here. You see what will change before anything is saved. Variables that are not in the file stay as
        they are.
      </p>
      <input
        type="file"
        accept=".csv,text/csv"
        className="form-control"
        aria-label="CSV file"
        onChange={async (e) => {
          const f = e.target.files?.[0]
          if (!f) return
          const t = await f.text()
          setText(t)
          check.mutate(t)
        }}
      />
      <Problem error={check.error ?? apply.error} />
      {r && (
        <>
          <div className="kx-chip op-found">
            <strong>{count(r.added)}</strong> new, <strong>{count(r.changed)}</strong> changed, {count(r.unchanged)} the same
            {r.problem_count > 0 && (
              <>
                , <strong>{count(r.problem_count)}</strong> lines with a problem, which are left out
              </>
            )}
          </div>
          {r.problems.length > 0 && (
            <div className="op-names">
              {r.problems.map((p) => (
                <div key={p}>{p}</div>
              ))}
            </div>
          )}
          {r.examples.length > 0 && (
            <table className="table op-table m-0">
              <thead>
                <tr>
                  <th>Before</th>
                  <th>After</th>
                </tr>
              </thead>
              <tbody>
                {r.examples.map(([a, b]) => (
                  <tr key={b.node}>
                    {[a, b].map((v, i) => (
                      <td key={i}>
                        <div className="op-mono text-truncate">{v.metric}</div>
                        <div className="kx-sub">
                          {v.group}
                          {!v.enabled && ', paused'} {tagText(v.tags)}
                        </div>
                      </td>
                    ))}
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </>
      )}
    </Dialog>
  )
}
