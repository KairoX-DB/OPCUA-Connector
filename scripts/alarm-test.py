#!/usr/bin/env python3
"""Checks that alarms of an OPC UA server arrive in KairoX, against a simulated server.

A second OPC UA client listens beside the connector and writes down every alarm
step. Then the connector is killed, KairoX goes away and the server restarts.
At the end of each part, every step the second client saw while the connector
was connected must be in KairoX, and KairoX's open alarms must be the server's.

  pip install asyncua==3.0.1
  docker run -d --name plc-alarms --network host mcr.microsoft.com/iotedge/opc-plc \\
      --pn=50000 --aa --alm --ses --ut --wp=8099
  cargo build
  python3 scripts/alarm-test.py                       # KairoX is played by this script
  python3 scripts/alarm-test.py --kairox http://127.0.0.1:8080 --key KEY   # a real KairoX
  python3 scripts/alarm-test.py --addon http://127.0.0.1:8094 --key TOKEN  # its Events add-on alone

"Away" is made by this script, which passes requests on to the real one.

The whole chain, with a KairoX that asks for a sign-in:

  KAIROX_ADMIN_PASSWORD=... python3 scripts/alarm-test.py --kairox http://127.0.0.1:8080 --admin \\
      --stop kairox --stop kairox-events --stop cassandra

--admin: the connector asks KairoX for access and this script accepts, as an
administrator would. --stop: a container on this computer that is killed for
10 seconds. Never do that to a KairoX that somebody uses.

Takes about 90 seconds, and one minute more for each --stop. Uses its own data
folder and a new stream each time.
"""
import argparse, asyncio, atexit, base64, collections, gzip, json, os, shlex, signal, subprocess, sys, tempfile, threading, time
import urllib.error, urllib.request
from datetime import timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from asyncua import Client, ua
from asyncua.common.methods import call_method_with_variants

A = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
A.add_argument("--server", default="opc.tcp://127.0.0.1:50000")
A.add_argument("--container", default="plc-alarms", help="restarted during the test")
A.add_argument("--binary", default="target/debug/kairox-opcua")
A.add_argument("--kairox", help="a real KairoX with the Events add-on")
A.add_argument("--key", default="")
A.add_argument("--addon", help="the Events add-on without KairoX; --key is its token")
A.add_argument("--admin", action="store_true", help="ask for access; the password is in KAIROX_ADMIN_PASSWORD")
A.add_argument("--stop", action="append", default=[], metavar="CONTAINER", help="kill it for 10 s; can be repeated")
A = A.parse_args()
if A.admin and not A.kairox:
    sys.exit("--admin needs --kairox")
PORT, PAGE = 18086, 18087
PREFIX = f"alarmtest{int(time.time())}"
STREAM = f"{PREFIX}.plc"


def http(method, url, body=None, headers={}):
    r = urllib.request.Request(url, method=method, data=None if body is None else json.dumps(body).encode())
    for k, v in {"content-type": "application/json", **headers}.items():
        r.add_header(k, v)
    with urllib.request.build_opener(urllib.request.ProxyHandler({})).open(r, timeout=20) as a:
        return json.loads(a.read() or b"{}"), a.headers


class StandIn:
    """Keeps steps as the alarms API is specified: each once, the newest state wins."""
    saves = True

    def __init__(self):
        self.steps, self.posted, self.away, self.lock = {}, 0, False, threading.Lock()
        self.sent = 0
        me = self

        class H(BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def do_POST(self):
                raw = self.rfile.read(int(self.headers["content-length"]))
                if self.headers.get("content-encoding") == "gzip":
                    raw = gzip.decompress(raw)
                code, out = 200, b"{}"
                if me.away:
                    code, out = 503, b'{"errors":["away"]}'
                elif not me.saves:
                    code, out = me.pass_on(self.path, raw)
                elif self.path == "/api/v1/alarms":
                    b = json.loads(raw)
                    with me.lock:
                        for a in b["alarms"]:
                            me.posted += 1
                            key = (a["alarm"], a.get("branch"), a["time"], a.get("id"), json.dumps(a, sort_keys=True))
                            me.steps.setdefault(key, a)
                self.send_response(code)
                self.send_header("content-length", str(len(out)))
                self.end_headers()
                self.wfile.write(out)

        s = ThreadingHTTPServer(("127.0.0.1", PORT), H)
        threading.Thread(target=s.serve_forever, daemon=True).start()
        self.url, self.key = f"http://127.0.0.1:{PORT}", ""

    def pause(self):
        self.away = True

    def resume(self):
        self.away = False

    def all(self):
        with self.lock:
            return list(self.steps.values())

    def open(self):
        now = {}
        for a in sorted(self.all(), key=lambda a: a["time"]):
            k = (a["alarm"], a.get("branch") or "")
            if a.get("action") == "lost":
                now.pop(k, None)
            elif a["state"].get("open"):
                now[k] = a["state"]
            else:
                now.pop(k, None)
        return {k: (s.get("active"), s.get("acknowledged")) for k, s in now.items()}


class Real(StandIn):
    """Passes everything on to a real KairoX, or to its Events add-on."""
    saves = False

    def __init__(self):
        super().__init__()
        self.real = (A.kairox or A.addon).rstrip("/")
        self.auth = {"authorization": f"Bearer {A.key}"} if A.key else {}
        if A.admin:
            login = "admin:" + os.environ["KAIROX_ADMIN_PASSWORD"]
            self.auth = {"authorization": "Basic " + base64.b64encode(login.encode()).decode()}
            self.url = self.real

    def accept(self, code):
        """Let the connector that shows this code have its key."""
        at = f"{self.real}/api/v1/connectors/requests"
        r = next(r for r in http("GET", at, None, self.auth)[0]["requests"] if r["code"] == code)
        assert r["events"] and r["metrics"] == f"{PREFIX}.*", r
        http("POST", f"{at}/{r['id']}/accept", {}, self.auth)

    def path(self, p):
        return self.real + (p if A.kairox else p.removeprefix("/api/v1"))

    def pass_on(self, path, raw):
        if A.addon and "alarms" not in path:
            return 204, b""
        body = json.loads(raw)
        try:
            out, _ = http("POST", self.path(path), body, self.auth)
        except urllib.error.HTTPError as e:
            return e.code, e.read()
        self.posted += len(body.get("alarms", []))
        return 200, json.dumps(out).encode()

    def ask(self, what, body):
        return http("POST", self.path(f"/api/v1/alarms/{what}"), body, self.auth)[0]

    def all(self):
        after, out = None, []
        while True:
            r = self.ask("query", {"filter": {"streams": [STREAM]}, "limit": 10000, **({"after": after} if after else {})})
            out += r["alarms"]
            after = r.get("next")
            if not after:
                return out

    def open(self):
        got = self.ask("active", {"filter": {"streams": [STREAM]}, "limit": 10000})["alarms"]
        return {(a["alarm"], a.get("branch") or ""): (a.get("active"), a.get("acknowledged")) for a in got}


FIELDS = [(2041, ["EventId"]), (2041, ["EventType"]), (2041, ["Time"]), (2782, []), (2782, ["Retain"]), (2782, ["BranchId"]),
          (2881, ["AckedState", "Id"]), (2915, ["ActiveState", "Id"])]


class Listener:
    """The second client."""

    def __init__(self):
        self.steps = []

    async def __aenter__(self):
        self.c = Client(A.server)
        await self.c.connect()
        self.sub = await self.c.create_subscription(200, None)

        def explode(l):
            self.steps += [dict(zip(("id", "type", "time", "alarm", "open", "branch", "acked", "active"),
                                    [v.Value for v in e.EventFields]), at=time.time()) for e in l.Events]
            return []

        self.sub._explode_events = explode
        f = ua.EventFilter()
        for t, p in FIELDS:
            o = ua.SimpleAttributeOperand(TypeDefinitionId=ua.NodeId(t), BrowsePath=[ua.QualifiedName(x, 0) for x in p])
            o.AttributeId = ua.AttributeIds.Value if p else ua.AttributeIds.NodeId
            f.SelectClauses.append(o)
        r = ua.MonitoredItemCreateRequest()
        r.ItemToMonitor.NodeId, r.ItemToMonitor.AttributeId = ua.NodeId(2253), ua.AttributeIds.EventNotifier
        r.MonitoringMode = ua.MonitoringMode.Reporting
        r.RequestedParameters.ClientHandle, r.RequestedParameters.QueueSize = 1, 10000
        r.RequestedParameters.Filter = f
        p = ua.CreateMonitoredItemsParameters(self.sub.subscription_id, ua.TimestampsToReturn.Both, [r])
        (await self.c.uaclient.create_monitored_items(p))[0].StatusCode.check()
        await self.refresh()
        return self

    async def refresh(self):
        await call_method_with_variants(self.c.get_node(ua.NodeId(2782)), ua.NodeId(3875),
                                        [ua.Variant(self.sub.subscription_id, ua.VariantType.UInt32)])

    async def __aexit__(self, *a):
        try:
            await asyncio.wait_for(self.c.disconnect(), 3)
        except Exception:
            pass

    def alarms(self):
        return [s for s in self.steps if s["alarm"] is not None and s["alarm"].Identifier]

    def open(self):
        now = {}
        for s in self.alarms():
            now[(s["alarm"].to_string(), s["branch"].to_string() if s["branch"] and s["branch"].Identifier else "")] = s
        return {k: (s["active"], s["acked"]) for k, s in now.items() if s["open"]}

    async def acknowledge(self):
        s = [s for s in self.alarms() if s["open"] and s["acked"] is False and not (s["branch"] and s["branch"].Identifier)][-1]
        await call_method_with_variants(self.c.get_node(s["alarm"]), ua.NodeId(9111), [
            ua.Variant(s["id"], ua.VariantType.ByteString),
            ua.Variant(ua.LocalizedText("seen by the test"), ua.VariantType.LocalizedText)])
        return s["alarm"].to_string()


class Connector:
    def __init__(self, kairox):
        self.dir = tempfile.mkdtemp(prefix="alarm-test-")
        self.base = f"http://127.0.0.1:{PAGE}/api"
        self.cookie = {"x-kairox": "1"}
        self.start()
        code = json.load(open(f"{self.dir}/setup-code"))
        _, h = http("POST", f"{self.base}/setup",
                    {"code": code, "password": os.urandom(12).hex(), "name": "alarm-test", "prefix": PREFIX}, self.cookie)
        self.cookie["cookie"] = h["set-cookie"].split(";")[0]
        if A.admin:
            kairox.accept(self.call("POST", "/kairox/ask", {"url": kairox.url})["code"])
            for _ in range(60):
                if (now := self.call("GET", "/kairox/ask"))["state"] != "waiting":
                    break
                time.sleep(0.5)
            if now["state"] != "connected":
                sys.exit(f"the connector got no access: {now}")
        else:
            self.call("PUT", "/kairox", {"url": kairox.url, "key": kairox.key})
        self.id = self.call("POST", "/connections", {
            "id": "", "name": "plc", "url": A.server, "policy": "None", "mode": "None", "login": {"kind": "anonymous"},
            "alarms": {"record": "alarms", "min_severity": 1}})["id"]

    def call(self, method, path, body=None):
        return http(method, self.base + path, body, self.cookie)[0]

    def start(self):
        env = dict(os.environ, KAIROX_OPCUA_DATA=self.dir, KAIROX_OPCUA_LISTEN=f"127.0.0.1:{PAGE}", KAIROX_OPCUA_HTTP="1")
        self.log = open(f"{self.dir}/log", "a")
        self.p = subprocess.Popen([A.binary], env=env, stdout=self.log, stderr=self.log)
        atexit.register(self.p.kill)
        for _ in range(100):
            try:
                http("GET", f"{self.base}/session")
                return
            except (OSError, urllib.error.URLError):
                time.sleep(0.1)
        sys.exit(f"the connector did not start, see {self.dir}/log")

    def kill(self):
        self.p.send_signal(signal.SIGKILL)
        self.p.wait()


def docker(*what):
    subprocess.run(["docker", *what], check=True, stdout=subprocess.DEVNULL)


async def settled(kairox, seen, wait):
    """Whether KairoX's open alarms become the server's within `wait` seconds."""
    end = time.time() + wait
    while True:
        try:
            got, want = await asyncio.to_thread(kairox.open), seen.open()
            if got == want:
                return True, len(got), {}
        except OSError as e:
            got, want = {}, {"error": str(e)}
        if time.time() > end:
            diff = {k: (got.get(k), want.get(k)) for k in got.keys() | want.keys() if got.get(k) != want.get(k)}
            return False, len(got), diff
        await asyncio.sleep(0.3)


def missing(kairox, seen, frm, to):
    have = {(a["alarm"], a.get("id")) for a in kairox.all()}
    want = {(s["alarm"].to_string(), s["id"].hex()) for s in seen.alarms() if frm <= s["at"] <= to}
    return len(want), len(want - have)


async def main():
    kairox = Real() if A.kairox or A.addon else StandIn()
    bad = 0

    def say(what, ok, text):
        nonlocal bad
        bad += not ok
        print(f"{'PASS' if ok else 'FAIL'}  {what}: {text}", flush=True)

    async def compare(what, seen, frm, wait=15):
        await asyncio.sleep(1)
        ok, n, diff = await settled(kairox, seen, wait)
        await asyncio.sleep(2)
        to, end = time.time() - 3, time.time() + (wait if wait > 15 else 0)
        while True:
            try:
                steps, gone = await asyncio.to_thread(missing, kairox, seen, frm, to)
            except OSError:
                steps, gone = 0, 1
            if not gone or time.time() > end:
                break
            await asyncio.sleep(1)
        say(what, ok and not gone, f"{n} alarms open, same as the server {diff or ''}; {steps} steps seen, {gone} missing")

    async with Listener() as seen:
        conn = Connector(kairox)
        await asyncio.sleep(3)
        t = time.time()
        await asyncio.sleep(12)
        await compare("running", seen, t)

        alarm = await seen.acknowledge()
        ok = False
        for _ in range(40):
            await asyncio.sleep(0.25)
            hit = [a for a in await asyncio.to_thread(kairox.all) if a["alarm"] == alarm and a.get("action") == "acknowledged"]
            if ok := any(a.get("comment") == "seen by the test" and a.get("user") for a in hit):
                break
        say("acknowledged on the server", ok, "saved with who and the comment" if ok else "not saved")

        conn.kill()
        await asyncio.sleep(8)
        conn.start()
        await asyncio.sleep(3)
        t = time.time()
        await asyncio.sleep(5)
        await compare("connector killed for 8 s", seen, t)

        if not A.admin:
            t = time.time()
            await asyncio.to_thread(kairox.pause)
            await asyncio.sleep(10)
            await asyncio.to_thread(kairox.resume)
            await asyncio.sleep(3)
            await compare("KairoX away for 10 s", seen, t)

        for name in A.stop:
            t = time.time()
            await asyncio.to_thread(docker, "kill", name)
            await asyncio.sleep(10)
            await asyncio.to_thread(docker, "start", name)
            await asyncio.sleep(3)
            await compare(f"{name} killed for 10 s", seen, t, 120)

    before = {a for a in kairox.open()}
    docker("restart", "-t", "1", A.container)
    for _ in range(60):
        try:
            async with Listener() as seen:
                await asyncio.sleep(12)
                # The connector may take a few seconds longer than the listener.
                await compare("OPC UA server restarted", seen, time.time() - 5)
                break
        except (OSError, ua.UaError, asyncio.TimeoutError):
            await asyncio.sleep(1)
    else:
        say("OPC UA server restarted", False, "it did not come back")
    steps = kairox.all()
    names = collections.Counter(a.get("action") or "state only" for a in steps)
    print("steps saved:", len(steps), dict(names))
    if kairox.posted > len(steps):
        print("sent twice and saved once:", kairox.posted - len(steps))
    print("alarms open before the server restart:", len(before))
    conn.kill()
    print(f"connector log and data: {conn.dir}")
    sys.exit(bad > 0)


asyncio.run(main())
