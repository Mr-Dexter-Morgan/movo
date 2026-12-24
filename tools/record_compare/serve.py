"""The page that puts two texts of one record side by side, plays every place that differs and keeps what the listener says is right.

.venv/Scripts/python.exe -X utf8 tools/record_compare/serve.py [--port 8731] [--open]

Shows the records that still have their sound, newest first; new ones appear by themselves. Texts are made from the page, one at a
time, each run under guarded-run (memory cap of its model; the time limit, six times the sound, is only against a hang). A new
model: an entry in <data>/models.json (see store.py), read at every request; a new engine: a module in engines/ (see texts.py).
Answers this computer only. Records are never changed; everything made goes to <data>.
"""
import argparse
import array
import json
import os
import re
import socket
import struct
import subprocess
import sys
import threading
import wave
import webbrowser
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlparse

sys.path.insert(0, str(Path(__file__).resolve().parent))
import store  # noqa: E402

HERE = Path(__file__).resolve().parent
GUARD = Path.home() / ".claude/tools/sandbox-run/guarded-run.ps1"
VERDICTS = {"left", "right", "both", "neither", "unclear"}
jobs: list[dict] = []  # {record, text, name, state: waits|runs|failed, why}
running: list[subprocess.Popen] = []
wake = threading.Condition()
marking = threading.Lock()


def seconds(folder: Path) -> float:
    return max([p.stat().st_size / 32000 for p in (folder / f"{n}.wav" for n in store.STREAMS) if p.exists()], default=0)


def records() -> list[dict]:
    out = []
    for folder in sorted(store.records_dir().iterdir(), reverse=True):
        if not seconds(folder) or not (folder / "record.md").exists():
            continue
        meta = store.read(folder / "meta.json", {})
        ready = {p.stem: store.read(p, {}) for p in sorted((store.data_dir() / "variants" / folder.name).glob("*.json"))}
        out.append({"id": folder.name, "app": meta.get("app") or "", "seconds": round(seconds(folder)), "ready": {k: v.get("secs") for k, v in ready.items()},
                    "names": {k: v["name"] for k, v in ready.items()}, "marks": len(store.read(store.data_dir() / "marks" / f"{folder.name}.json", []))})
    return out


def state() -> dict:
    with wake:
        return {"records": records(), "models": [{"id": k, "name": m["name"], "options": store.engine(m).OPTIONS} for k, m in store.models().items()], "jobs": [dict(j) for j in jobs]}


def compare(rid: str, left: str, right: str) -> dict:
    store.record(rid)
    folder = store.data_dir() / "variants" / rid
    names = {p.stem for p in folder.glob("*.json")}
    if not {left, right} <= names:
        raise ValueError("no such text")
    texts = {k: store.read(folder / f"{k}.json", {})["words"] for k in names}
    rows, places, starts = [], [], store.lines(rid)
    for n in store.STREAMS:
        if n in texts[left] and n in texts[right]:
            r, p = store.rows(texts[left][n], texts[right][n], n, starts[n])
            rows += [{"t": t, "who": n, "sides": [[[w, None if i is None else i + len(places)] for w, i in side] for side in sides]} for t, *sides in r]
            places += p
    rows.sort(key=lambda r: r["t"])
    marks = store.read(store.data_dir() / "marks" / f"{rid}.json", [])
    for p in places:
        for m in marks:
            if m["stream"] != p["stream"]:
                continue
            if store.same_place(m, p):
                p["mark"] = {"verdict": m["verdict"], "text": m.get("text", "")}
            elif m["truths"] and m["a"] < p["b"] and p["a"] < m["b"]:
                p["before_marked"] = " / ".join(t or "нічого" for t in m["truths"])
    known = [m for m in marks if m["truths"]]
    score = {k: sum(store.says(t.get(m["stream"], []), m) for m in known) for k, t in texts.items()}
    return {"rows": rows, "places": places, "known": len(known), "score": score}


def mark(d: dict) -> None:
    store.record(d["record"])
    m = {k: d[k] for k in ("stream", "a", "b", "before", "after", "left", "right", "verdict")}
    if m["stream"] not in store.STREAMS or not (m["verdict"] is None or m["verdict"] in VERDICTS):
        raise ValueError("bad mark")
    m["a"], m["b"] = float(m["a"]), float(m["b"])
    m["text"] = str(d.get("text") or "").strip()
    m["truths"] = {"left": [m["left"]], "right": [m["right"]], "both": [m["left"], m["right"]]}.get(m["verdict"], [m["text"]] if m["text"] else [])
    path = store.data_dir() / "marks" / f"{d['record']}.json"
    with marking:
        marks = [x for x in store.read(path, []) if not (x["stream"] == m["stream"] and store.same_place(x, m))]
        store.write(path, marks + ([m] if m["verdict"] else []))


class Both:
    """The record as one stereo WAV, «Я» on the left and the others on the right, made as it is read."""

    def __init__(self, rid: str):
        folder = store.record(rid)
        self.streams = [wave.open(str(p), "rb") if p.exists() else None for p in (folder / f"{n}.wav" for n in store.STREAMS)]
        self.frames = max((w.getnframes() for w in self.streams if w), default=0)
        body = self.frames * 4
        self.head = b"RIFF" + struct.pack("<I", 36 + body) + b"WAVEfmt " + struct.pack("<IHHIIHH", 16, 1, 2, 16000, 64000, 4, 16) + b"data" + struct.pack("<I", body)
        self.size = len(self.head) + body

    def part(self, a: int, b: int) -> bytes:
        """Bytes a..b of the file."""
        out = self.head[a:b]
        a, b = max(a - len(self.head), 0), b - len(self.head)
        if b <= a:
            return out
        first, last = a // 4, min(-(-b // 4), self.frames)
        both = array.array("h", bytes((last - first) * 4))
        for side, w in enumerate(self.streams):
            if w and first < w.getnframes():
                w.setpos(first)
                one = array.array("h", w.readframes(last - first))
                both[side:side + 2 * len(one):2] = one
        return out + both.tobytes()[a - first * 4:b - first * 4]

    def close(self) -> None:
        for w in self.streams:
            if w:
                w.close()


def run_jobs() -> None:
    while True:
        with wake:
            while not any(j["state"] == "waits" for j in jobs):
                wake.wait()
            job = next(j for j in jobs if j["state"] == "waits")
            job["state"] = "runs"
        why = ""
        try:
            way = store.text(job["text"])[0]
            if way.get("gpu_mb"):
                free = int(subprocess.check_output(["nvidia-smi", "--query-gpu=memory.free", "--format=csv,noheader,nounits"]).split()[0])
                if free < way["gpu_mb"] + 2000:
                    why = f"Замало вільної пам'яті відеокарти: {free} МБ, треба {way['gpu_mb'] + 2000}"
            if not why:
                limit = max(1800, int(6 * seconds(store.record(job["record"]))))
                r = subprocess.Popen(["pwsh", "-NoProfile", "-File", str(GUARD), "-MemMB", str(way["mem_mb"]), "-TimeSec", str(limit), "--",
                                    way["python"], "-X", "utf8", str(HERE / "texts.py"), job["record"], job["text"]],
                                   stdout=subprocess.PIPE, stderr=subprocess.STDOUT, encoding="utf-8", errors="replace", env={**os.environ, "HF_HUB_OFFLINE": "1"},
                                   creationflags=subprocess.BELOW_NORMAL_PRIORITY_CLASS | subprocess.CREATE_NO_WINDOW)
                with wake:
                    running[:] = [r]
                said = r.communicate()[0]
                with wake:
                    running.clear()
                print(job["record"], job["text"], said.strip()[-1500:], flush=True)
                if r.returncode and not job.get("stopped"):
                    why = {124: "Не завершено: спрацювала межа часу", 137: f"Забракло пам'яті: межа {way['mem_mb']} МБ"}.get(r.returncode) or next((x for x in said.splitlines() if x.startswith("Старий запис")), "Помилка, подробиці у вікні програми")
        except Exception as e:  # the queue goes on whatever one run does
            why = f"Помилка: {e}"
        with wake:
            if why:
                job.update(state="failed", why=why)
            else:
                jobs.remove(job)


class Page(BaseHTTPRequestHandler):
    def answer(self, body, kind="application/json; charset=utf-8", code=200):
        body = body if isinstance(body, bytes) else json.dumps(body, ensure_ascii=False).encode()
        self.send_response(code)
        for k, v in {"Content-Type": kind, "Content-Length": str(len(body)), "Cache-Control": "no-store", "X-Content-Type-Options": "nosniff",
                     "Content-Security-Policy": "default-src 'self'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; frame-ancestors 'none'"}.items():
            self.send_header(k, v)
        self.end_headers()
        self.wfile.write(body)

    def sound(self, rid: str) -> None:
        STEP = 1 << 20
        both = Both(rid)
        try:
            asked = re.fullmatch(r"bytes=(\d+)-(\d*)", self.headers.get("Range", ""))
            a = int(asked[1]) if asked else 0
            b = min(int(asked[2]) + 1 if asked and asked[2] else both.size, both.size)
            if a >= b:
                return self.answer(b"", "audio/wav", 416)
            self.send_response(206 if asked else 200)
            for k, v in {"Content-Type": "audio/wav", "Content-Length": str(b - a), "Accept-Ranges": "bytes", "Cache-Control": "no-store"}.items():
                self.send_header(k, v)
            if asked:
                self.send_header("Content-Range", f"bytes {a}-{b - 1}/{both.size}")
            self.end_headers()
            for at in range(a, b, STEP):
                self.wfile.write(both.part(at, min(at + STEP, b)))
        except ConnectionError:  # the player asks for another place and leaves this answer
            pass
        finally:
            both.close()

    def handled(self, what) -> None:
        # only this page: another site must not reach the records through the person's browser
        host = f"127.0.0.1:{self.server.server_port}"
        if self.headers.get("Host") != host or self.headers.get("Origin", f"http://{host}") != f"http://{host}":
            return self.answer({"error": "not from this page"}, code=403)
        try:
            what()
        except (SystemExit, ValueError, KeyError, TypeError, IndexError) as e:
            self.answer({"error": str(e)}, code=400)

    def do_GET(self):
        url = urlparse(self.path)
        q = {k: v[0] for k, v in parse_qs(url.query).items()}

        def what():
            if url.path == "/":
                self.answer((HERE / "page.html").read_bytes(), "text/html; charset=utf-8")
            elif url.path == "/api/state":
                self.answer(state())
            elif url.path == "/api/compare":
                self.answer(compare(q["record"], q["left"], q["right"]))
            elif url.path == "/sound":
                self.sound(q["record"])
            else:
                self.answer({"error": "nothing here"}, code=404)

        self.handled(what)

    def do_POST(self):
        def what():
            if self.headers.get("Content-Type") != "application/json":
                raise ValueError("needs JSON")
            d = json.loads(self.rfile.read(min(int(self.headers["Content-Length"]), 100_000)))
            if self.path == "/api/mark":
                mark(d)
            elif self.path in ("/api/make", "/api/stop"):
                store.record(d["record"])
                this = (d["record"], d["text"])
                name = store.text(d["text"])[2]
                with wake:
                    if self.path == "/api/make":
                        jobs[:] = [j for j in jobs if (j["record"], j["text"]) != this or j["state"] != "failed"]
                        if not any((j["record"], j["text"]) == this for j in jobs):
                            jobs.append({"record": this[0], "text": this[1], "name": name, "state": "waits", "why": ""})
                            wake.notify()
                    for j in [j for j in jobs if (j["record"], j["text"]) == this and self.path == "/api/stop"]:
                        if j["state"] == "runs":
                            j["stopped"] = True
                            for r in running:
                                r.kill()  # guarded-run takes its whole tree with it
                        else:
                            jobs.remove(j)
            else:
                raise ValueError("nothing here")
            self.answer({"ok": True})

        self.handled(what)

    def log_message(self, *_):
        pass


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", type=int, default=8731)
    ap.add_argument("--open", action="store_true")
    a = ap.parse_args()
    url = f"http://127.0.0.1:{a.port}/"
    with socket.socket() as probe:  # Windows would let a second copy take the same port
        probe.settimeout(0.3)
        if probe.connect_ex(("127.0.0.1", a.port)) == 0:
            print("already runs:", url)
            if a.open:
                webbrowser.open(url)
            return 0
    server = ThreadingHTTPServer(("127.0.0.1", a.port), Page)
    threading.Thread(target=run_jobs, daemon=True).start()
    print(url, flush=True)
    if a.open:
        webbrowser.open(url)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    return 0


if __name__ == "__main__":
    sys.exit(main())
