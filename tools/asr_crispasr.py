"""Whole recordings through a model of CrispASR (https://github.com/CrispStrobe/CrispASR, MIT). Local only.

python -X utf8 tools/asr_crispasr.py --exe <crispasr.exe> --backend moss-diarize --model <file.gguf> --name moss --out <folder> <wav>...
    [--chunk 3600] [--score <folder with <dialog>.jsonl of the stored models>] [-- <more crispasr options>]

--chunk: seconds given to the model at once (its own default, 30, takes the whole-talk view from models made for it).
Writes <out>/<parent folder>-<wav name>-<name>.srt and .log. --score: the wavs are them.wav of the calls in samples/dialog;
prints the WER over whole calls for this model and the stored ones.
"""
import argparse
import re
import subprocess
import sys
import time
import wave
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from asr_compare import edits, load  # noqa: E402
from check_record import words  # noqa: E402


def text(srt: str) -> str:
    """The words of an .srt: no numbers, times, speaker labels or marks in brackets."""
    lines = [l for l in srt.splitlines() if l.strip() and "-->" not in l and not l.strip().isdigit()]
    return re.sub(r"\[[^\]]*\]|\(\s*speaker \d+\)", " ", " ".join(lines), flags=re.I)


def main() -> int:
    own, more = (sys.argv[1:], []) if "--" not in sys.argv else (sys.argv[1:sys.argv.index("--")], sys.argv[sys.argv.index("--") + 1:])
    ap = argparse.ArgumentParser()
    ap.add_argument("wavs", nargs="+", type=Path)
    ap.add_argument("--exe", required=True)
    ap.add_argument("--backend", required=True)
    ap.add_argument("--model", required=True)
    ap.add_argument("--name", required=True)
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--chunk", type=int, default=3600)
    ap.add_argument("--score", type=Path)
    ap.add_argument("--limit", type=float, default=300)
    a = ap.parse_args(own)
    a.out.mkdir(parents=True, exist_ok=True)
    total, wrong = 0, {}
    for wav in a.wavs:
        to = a.out / f"{wav.parent.name}-{wav.stem}-{a.name}"
        with wave.open(str(wav)) as w:
            length = w.getnframes() / w.getframerate()
        t = time.perf_counter()
        r = subprocess.run([a.exe, "--backend", a.backend, "-m", a.model, "-f", str(wav), "-t", "4", "-ck", str(a.chunk), "-n", "16000", "-of", str(to), "-osrt", *more],
                           capture_output=True, timeout=a.limit)
        to.with_suffix(".log").write_bytes(r.stderr)
        if r.returncode:
            sys.exit(f"{wav}: exit {r.returncode}, see {to}.log")
        said = words(text(to.with_suffix(".srt").read_text(encoding="utf-8")))
        print(f"{wav.parent.name}-{wav.stem}: {length:.0f} s of sound in {time.perf_counter() - t:.1f} s, {len(said)} words", flush=True)
        if a.score:
            refs, hyp, _ = load(wav.parent, a.score / f"{wav.parent.name}.jsonl")
            ref = [x for r in refs for x in r]
            total += len(ref)
            for m, h in {**{m: [x for i in range(len(refs)) for x in h.get(i, [])] for m, h in hyp.items()}, a.name: said}.items():
                n = edits(ref, h)
                wrong[m] = wrong.get(m, 0) + n
                print(f"   {m}: {n / len(ref):.3f}", flush=True)
    for m, n in wrong.items():
        print(f"all, {total} words, {m}: {n / total:.3f}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
