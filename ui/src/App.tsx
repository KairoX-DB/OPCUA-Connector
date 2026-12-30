import {
  IconAdjustments,
  IconBell,
  IconDatabase,
  IconHandClick,
  IconLayoutDashboard,
  IconLogout,
  IconMoon,
  IconPlugConnected,
  IconSettings,
  IconSun,
  IconActivityHeartbeat,
} from '@tabler/icons-react'
import { useQueryClient } from '@tanstack/react-query'
import { Link, NavLink, Navigate, Route, Routes } from 'react-router'
import { api } from './api.ts'
import Logo from './components/Logo.tsx'
import { useSession, useStatus } from './hooks.ts'
import { SetupScreen, SignInScreen } from './pages/Auth.tsx'
import Alarms from './pages/Alarms.tsx'
import Groups from './pages/Groups.tsx'
import LiveView from './pages/Live.tsx'
import Overview from './pages/Overview.tsx'
import Pick from './pages/Pick.tsx'
import Recorded from './pages/Recorded.tsx'
import Servers from './pages/Servers.tsx'
import Setup from './pages/Setup.tsx'
import Settings from './pages/Settings.tsx'
import { useTheme } from './theme.ts'

const NAV = [
  { to: '/', label: 'Overview', icon: IconLayoutDashboard, end: true },
  { to: '/servers', label: 'Servers', icon: IconPlugConnected },
  { to: '/pick', label: 'Pick variables', icon: IconHandClick, admin: true },
  { to: '/recorded', label: 'Recorded', icon: IconDatabase },
  { to: '/alarms', label: 'Alarms', icon: IconBell },
  { to: '/live', label: 'Live view', icon: IconActivityHeartbeat },
  { to: '/groups', label: 'Speed groups', icon: IconAdjustments },
  { to: '/settings', label: 'Settings', icon: IconSettings },
]

export default function App() {
  const [theme, toggle] = useTheme()
  const session = useSession()
  const s = session.data
  if (!s)
    return (
      <div className="kx-auth">
        {session.error && <div className="kx-auth-card">{session.error.message}</div>}
      </div>
    )
  if (s.setup) return <SetupScreen />
  if (!s.role) return <SignInScreen viewer={s.viewer} />
  return <Shell admin={s.role === 'admin'} name={s.name ?? ''} theme={theme} toggle={toggle} />
}

function Shell({ admin, name, theme, toggle }: { admin: boolean; name: string; theme: string; toggle: () => void }) {
  const client = useQueryClient()
  const status = useStatus()
  const pending = status.data?.connections.reduce((n, c) => n + c.pending, 0) ?? 0
  const signOut = async () => {
    await api.signOut().catch(() => {})
    await client.resetQueries()
  }
  return (
    <div className="kx-shell">
      <div aria-hidden="true" className="kx-orb kx-orb-a" />
      <div aria-hidden="true" className="kx-orb kx-orb-b" />
      <nav className="kx-top kx-glass" aria-label="Main menu">
        <Link to="/" className="kx-brand" aria-label="Overview" title={`KairoX OPC UA connector ${status.data?.version ?? ''}`}>
          <Logo />
          <span className="op-brand">
            KairoX
            <small>OPC UA · {name}</small>
          </span>
        </Link>
        <div className="kx-navrow">
          {NAV.filter((n) => admin || !n.admin).map(({ to, label, icon: Icon, end }) => (
            <NavLink key={to} to={to} end={end} className="kx-nav">
              <Icon size={18} stroke={1.9} aria-hidden="true" />
              {label}
              {to === '/recorded' && pending > 0 && (
                <span className="kx-nav-badge" title={`${pending} new variables wait for your yes`}>
                  {pending > 99 ? '99+' : pending}
                </span>
              )}
            </NavLink>
          ))}
        </div>
        <div className="kx-top-end">
          <button
            type="button"
            className="kx-icon-btn"
            onClick={toggle}
            aria-label={theme === 'dark' ? 'Switch to light mode' : 'Switch to dark mode'}
          >
            {theme === 'dark' ? <IconSun size={18} /> : <IconMoon size={18} />}
          </button>
          <span aria-hidden="true" className="kx-vsep" />
          <span className="kx-badge">{admin ? 'Admin' : 'View only'}</span>
          <button type="button" className="kx-icon-btn plain" onClick={() => void signOut()} aria-label="Sign out" title="Sign out">
            <IconLogout size={18} />
          </button>
        </div>
      </nav>
      <main className="kx-main">
        <Routes>
          <Route index element={<Overview />} />
          <Route path="servers" element={<Servers />} />
          {admin && <Route path="pick" element={<Pick />} />}
          {admin && <Route path="setup" element={<Setup />} />}
          <Route path="recorded" element={<Recorded />} />
          <Route path="alarms" element={<Alarms />} />
          <Route path="live" element={<LiveView />} />
          <Route path="groups" element={<Groups />} />
          <Route path="settings" element={<Settings />} />
          <Route path="*" element={<Navigate to="/" replace />} />
        </Routes>
      </main>
    </div>
  )
}
