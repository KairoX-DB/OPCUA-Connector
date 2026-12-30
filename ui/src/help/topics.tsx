// What the "?" icons say. `doc` is a heading of docs/guide.md.
import type { ReactNode } from 'react'

export interface HelpEntry {
  title: string
  body: ReactNode
  example?: ReactNode
  doc: string
}

const entries = {
  overview: {
    title: 'Overview',
    body: <p>Shows whether every OPC UA server is connected, how much is being recorded, and whether KairoX is taking the readings.</p>,
    example: <p>If “Waiting on disk” keeps growing, KairoX can’t be reached. Nothing is lost: the readings are sent once it is back.</p>,
    doc: 'overview',
  },
  servers: {
    title: 'OPC UA servers',
    body: <p>The PLCs, DCS or gateways this connector reads from. Each one is read on its own, so a problem with one does not stop the others.</p>,
    example: <p>A plant with one DCS and two boiler PLCs has three servers here: <code>dcs1</code>, <code>boiler1</code>, <code>boiler2</code>.</p>,
    doc: 'add-an-opc-ua-server',
  },
  address: {
    title: 'Server address',
    body: <p>Where the OPC UA server listens. It starts with <code>opc.tcp://</code>. If you only know the computer, type its name or IP and press Find servers.</p>,
    example: <p><code>opc.tcp://192.168.1.20:4840</code></p>,
    doc: 'add-an-opc-ua-server',
  },
  connName: {
    title: 'Short name',
    body: <p>Goes into every metric name from this server, so two servers never mix.</p>,
    example: <p>With the name <code>dcs1</code>, a reading is stored as <code>acme.kolkata.dcs1.Area1.FIC101.PV</code>.</p>,
    doc: 'metric-names-and-tags',
  },
  security: {
    title: 'Security',
    body: <p>How the connection is protected. Sign and encrypt is the safest. The strongest one that the server offers is already selected.</p>,
    example: <p>Pick None only for a first test on a closed network: anyone on that network could read or change the traffic.</p>,
    doc: 'security-and-certificates',
  },
  certificate: {
    title: 'Server certificate',
    body: <p>The server’s identity card. Compare the thumbprint with the one shown on the server, then trust it. If the server ever shows another certificate, recording stops until you trust the new one.</p>,
    example: <p>In UaExpert this is the “Trust Server Certificate” step.</p>,
    doc: 'security-and-certificates',
  },
  ownCertificate: {
    title: 'This connector’s certificate',
    body: <p>Servers can ask to trust the connector too. If a server rejects the connection, download this file and add it to the server’s trusted clients, or move it from its “rejected” list to “trusted”.</p>,
    example: <p>In Kepware: OPC UA Configuration Manager, Trusted Clients, Import.</p>,
    doc: 'security-and-certificates',
  },
  login: {
    title: 'Login on the server',
    body: <p>Who the connector signs in as. Use a user that may only read: this connector never writes to a server.</p>,
    example: <p>Create the user <code>kairox</code> on the DCS with read rights, and type its password here.</p>,
    doc: 'security-and-certificates',
  },
  pick: {
    title: 'Pick what to record',
    body: <p>Tick single variables, a folder, or the whole server. Names are made for you from the folders. A folder shows a tick when everything in it is recorded, and a dash when only some of it is. Click a recorded variable to see its metric and tags.</p>,
    example: <p>Tick <code>Area1</code> and keep only the endings PV, SP and OP: every loop in that area is recorded, without its hundreds of internal parameters.</p>,
    doc: 'pick-what-to-record',
  },
  endings: {
    title: 'Only these endings',
    body: <p>A DCS loop has many parameters. List the ones you want by the last part of their name. Empty records everything.</p>,
    example: <p><code>PV, SP, OP</code> records <code>FIC101.PV</code> but not <code>FIC101.ALARMLIMIT</code>.</p>,
    doc: 'pick-what-to-record',
  },
  watch: {
    title: 'New variables later',
    body: <p>The connector looks into ticked folders every 10 minutes. When someone adds a loop on the server, it can wait for your yes, or be recorded at once.</p>,
    example: <p>With “Ask me first”, a new <code>FIC205.PV</code> shows up under Recorded variables, New variables.</p>,
    doc: 'pick-what-to-record',
  },
  tags: {
    title: 'Your own tags',
    body: <p>Extra labels to filter and group by in KairoX. Write them as name=value, with commas between. The tag <code>node_id</code> is always added for you.</p>,
    example: <p><code>site=kolkata, area=boiler</code></p>,
    doc: 'metric-names-and-tags',
  },
  recorded: {
    title: 'Recorded variables',
    body: <p>Everything this connector records, with its last value. Search, tick several, or change all that match at once. For thousands of variables, export the CSV, edit it in Excel and import it again.</p>,
    example: <p>Search <code>FIC</code>, choose “All that match” and move them to the group Critical.</p>,
    doc: 'change-many-variables-at-once',
  },
  metric: {
    title: 'Metric name',
    body: <p>The name in KairoX. A new name is used for new readings only; the history stays under the old name.</p>,
    example: <p><code>acme.kolkata.dcs1.Area1.FIC101.PV</code></p>,
    doc: 'metric-names-and-tags',
  },
  alarms: {
    title: 'Open alarms',
    body: <p>Alarms on this server that are active, or wait for someone to acknowledge them. Every step is saved in KairoX. This page only shows them: operators acknowledge on their usual screen, and this connector never does it for them.</p>,
    example: <p>A tank overflows at 08:00, an operator acknowledges at 08:02, and the level is normal at 08:10. The alarm is listed here from 08:00 to 08:10, and KairoX keeps all three steps.</p>,
    doc: 'alarms-and-events',
  },
  recordAlarms: {
    title: 'Alarms and events',
    body: <p>Also saves what the server reports as an alarm: raised, acknowledged, cleared and so on. “All other events” adds the rest, such as logins and setpoint changes. Many servers send a lot of these. KairoX needs its Events add-on for both.</p>,
    example: <p>Start with <strong>Record alarms</strong>. Choose all other events if you also want to know who changed a setpoint.</p>,
    doc: 'alarms-and-events',
  },
  minSeverity: {
    title: 'Lowest severity',
    body: <p>OPC UA gives each alarm a severity from 1 to 1000, where 1000 is the most urgent. Less severe ones are not recorded. An alarm that is recorded once is followed until it ends.</p>,
    example: <p><code>500</code> leaves out information messages on most servers. What each number means is decided in your control system.</p>,
    doc: 'alarms-and-events',
  },
  live: {
    title: 'Live view',
    body: <p>Current values straight from the server, like the data view in UaExpert. Nothing here is recorded until you add it to a speed group. Up to 200 variables.</p>,
    example: <p>Not sure whether <code>FIC101.PV</code> is the right tag? Watch it here while someone moves the valve.</p>,
    doc: 'live-view',
  },
  groups: {
    title: 'Speed groups',
    body: <p>Variables in one group are checked at the same speed. Fast groups cost more on the server and in storage, so keep them for what needs it.</p>,
    example: <p>Pressure on Critical (1 s), temperatures on Normal (10 s), tank levels on Slow (1 min).</p>,
    doc: 'speed-groups',
  },
  mode: {
    title: 'When to store',
    body: <p>On change stores a value only when it changed, which saves a lot of space. Every check stores it each time, changed or not.</p>,
    example: <p>A tank level that stands still for an hour is 7 readings with On change and 3,600 at every check of 1 s.</p>,
    doc: 'unchanged-or-missing',
  },
  repeat: {
    title: 'Longest time without storing',
    body: <p>An unchanged value is stored again after this time. So a longer silence always means that data is missing, not that nothing changed. When a connection drops, the reading is also marked bad at that moment.</p>,
    example: <p>With 10 minutes: values at 10:00, 10:10 and 10:20 mean “unchanged”. Nothing after 10:20 means the connector was not running.</p>,
    doc: 'unchanged-or-missing',
  },
  deadband: {
    title: 'Ignore small changes',
    body: <p>Changes smaller than this are not stored. It is in the variable’s own unit. 0 stores every change.</p>,
    example: <p>0.1 on a temperature in °C ignores the noise between 80.02 and 80.07.</p>,
    doc: 'speed-groups',
  },
  kairoxFind: {
    title: 'Find and connect',
    body: <p>KairoX servers on this network are listed by themselves. Press Connect, then accept this connector in KairoX under Security, API keys. It gets a key that may only write metrics under your prefix.</p>,
    example: <p>Both pages show the same code, such as <code>K7M-2QX</code>. On another network, type the address: <code>172.16.0.10:8080</code></p>,
    doc: 'connect-to-kairox',
  },
  kairox: {
    title: 'KairoX server',
    body: <p>Where the readings go. In KairoX, open Security, API keys and create a key that may write metrics starting with your prefix, then paste it here. Saving sends one test reading.</p>,
    example: <p>Address <code>https://172.16.0.10:8080</code>, key allowed to write <code>acme.kolkata.*</code></p>,
    doc: 'connect-to-kairox',
  },
  prefix: {
    title: 'Metric prefix',
    body: <p>Goes in front of every metric name, so each client or plant has its own names. Changing it later affects new readings only.</p>,
    example: <p><code>acme.kolkata</code> gives <code>acme.kolkata.dcs1.Area1.FIC101.PV</code></p>,
    doc: 'metric-names-and-tags',
  },
  pattern: {
    title: 'Name pattern',
    body: <p>How metric names are built. <code>{'{path}'}</code> is the folder path and <code>{'{name}'}</code> only its last part. It applies to variables you add from now on.</p>,
    example: <p><code>{'{prefix}.{path}'}</code> leaves the server’s short name out, fine when there is only one server.</p>,
    doc: 'metric-names-and-tags',
  },
  passwords: {
    title: 'Logins for this page',
    body: <p>The admin can change everything. The view-only login sees the values and settings but can’t change them. These are separate from your KairoX users.</p>,
    example: <p>Lost the admin password? Run <code>kairox-opcua reset-password</code> on the connector’s server.</p>,
    doc: 'logins-for-the-page',
  },
  backup: {
    title: 'Export and import',
    body: <p>One file with the connector’s name and prefix, speed groups, OPC UA servers and every recorded variable with its metric and tags. It has no passwords, API keys or private keys. An import replaces these settings; readings in KairoX are not touched.</p>,
    example: <p>Moving to a new computer: export here, install the connector there, import the file, then type the passwords again.</p>,
    doc: 'export-and-import-settings',
  },
} satisfies Record<string, HelpEntry>

export type HelpTopic = keyof typeof entries
export const HELP: Record<HelpTopic, HelpEntry> = entries
