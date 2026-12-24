"""Whole recordings through VibeVoice-ASR on llama.cpp's server: who, when and what in one pass. Local only.

python -X utf8 tools/asr_vibevoice.py --model <folder with the two .gguf> --llama <llama-server.exe> --out <folder> <wav>...
    [--ctx 8192] [--context "names and words of the talk"] [--score <folder with <dialog>.jsonl of the stored models>]

Writes <out>/<parent folder>-<wav name>-vibevoice.json (segments, seconds, how the answer ended). --score: the wavs are
them.wav of the calls in samples/dialog; prints the WER over each whole call for this model and the stored ones, since the
model gives times to segments, not to words. Stops when less than 1.5 GB of video memory stays free.
"""
import argparse
import json
import re
import socket
import subprocess
import sys
import time
import urllib.request
import uuid
import wave
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from asr_compare import edits, load  # noqa: E402
from check_record import words  # noqa: E402

FREE_MB = 1500
NOTE = re.compile(r"\[[^\]]*\]")  # [Silence], [Music]: not words


def free_mb() -> int:
    return int(subprocess.check_output(["nvidia-smi", "--query-gpu=memory.free", "--format=csv,noheader,nounits"]).split()[0])


def segments(text: str) -> list[dict]:
    """The answer is JSON-like and may be cut: every whole object is taken."""
    out = []
    for m in re.finditer(r'\{[^{}]*?"Content"\s*:\s*"(?:[^"\\]|\\.)*"\s*\}', text):
        try:
            out.append(json.loads(m.group(0), strict=False))
        except ValueError:
            pass
    return out


def ask(port: int, wav: Path, context: str, limit: float) -> dict:
    edge = uuid.uuid4().hex
    part = lambda name, value: f'--{edge}\r\nContent-Disposition: form-data; name="{name}"\r\n\r\n{value}\r\n'.encode()
    body = part("response_format", "json") + part("temperature", "0") + (part("prompt", context) if context else b"")
    body += f'--{edge}\r\nContent-Disposition: form-data; name="file"; filename="a.wav"\r\nContent-Type: audio/wav\r\n\r\n'.encode()
    body += wav.read_bytes() + f"\r\n--{edge}--\r\n".encode()
    r = urllib.request.Request(f"http://127.0.0.1:{port}/v1/audio/transcriptions", body, {"Content-Type": f"multipart/form-data; boundary={edge}"})
    with urllib.request.urlopen(r, timeout=limit) as f:
        return json.load(f)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("wavs", nargs="+", type=Path)
    ap.add_argument("--model", type=Path, required=True)
    ap.add_argument("--llama", type=Path, required=True)
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--ctx", type=int, default=8192)
    ap.add_argument("--context", default="")
    ap.add_argument("--score", type=Path)
    ap.add_argument("--limit", type=float, default=900)
    a = ap.parse_args()
    a.out.mkdir(parents=True, exist_ok=True)
    text = next(p for p in a.model.glob("*.gguf") if not p.name.startswith("mmproj"))
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    log = open(a.out / "vibevoice-server.log", "w", encoding="utf-8")
    p = subprocess.Popen([str(a.llama), "-m", str(text), "--mmproj", str(next(a.model.glob("mmproj*.gguf"))), "--host", "127.0.0.1", "--port", str(port),
                          "-c", str(a.ctx), "-np", "1", "-t", "4", "-ngl", "99", "-fa", "on", "-ctk", "q8_0", "-ctv", "q8_0", "--no-warmup"], stdout=log, stderr=log)
    total, wrong = 0, {}
    try:
        for _ in range(240):
            if p.poll() is not None:
                sys.exit(f"the server stopped, see {log.name}")
            try:
                urllib.request.urlopen(f"http://127.0.0.1:{port}/health", timeout=2)
                break
            except OSError:
                time.sleep(0.5)
        print("ready, video memory free:", free_mb(), "MB", flush=True)
        for wav in a.wavs:
            if free_mb() < FREE_MB:
                sys.exit(f"only {free_mb()} MB of video memory free: stopped")
            with wave.open(str(wav)) as w:
                length = w.getnframes() / w.getframerate()
            t = time.perf_counter()
            answer = ask(port, wav, a.context, a.limit)
            secs, segs = time.perf_counter() - t, segments(answer["text"])
            name = f"{wav.parent.name}-{wav.stem}"
            (a.out / f"{name}-vibevoice.json").write_text(json.dumps({"secs": round(secs, 1), "length": length, "usage": answer.get("usage"), "segments": segs, "tail": answer["text"][-200:]},
                                                                     ensure_ascii=False, indent=1), encoding="utf-8", newline="\n")
            print(f"{name}: {length:.0f} s of sound in {secs:.1f} s, {len(segs)} segments to {segs[-1].get('End', '?') if segs else '-'}, "
                  f"{len({s.get('Speaker') for s in segs})} speakers, free {free_mb()} MB", flush=True)
            if a.score:
                refs, hyp, _ = load(wav.parent, a.score / f"{wav.parent.name}.jsonl")
                ref = [x for r in refs for x in r]
                total += len(ref)
                said = {m: [x for i in range(len(refs)) for x in h.get(i, [])] for m, h in hyp.items()}
                said["vibevoice"] = [x for s in segs for x in words(NOTE.sub(" ", s["Content"]))]
                for m, h in said.items():
                    n = edits(ref, h)
                    wrong[m] = wrong.get(m, 0) + n
                    print(f"   {m}: {n / len(ref):.3f}", flush=True)
        for m, n in wrong.items():
            print(f"all, {total} words, {m}: {n / total:.3f}")
    finally:
        p.kill()
        p.wait()
        log.close()
    return 0


if __name__ == "__main__":
    sys.exit(main())
