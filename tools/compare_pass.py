"""The clean pass of real records done two ways: how many lines, words and seconds, and the lines that came out different.

python -X utf8 tools/compare_pass.py <record name> [...] --a "<movo --record options>" --b "<options>" [--exe-a f] [--exe-b f] [--show 12]

Works on copies of %AppData%/Movo/records/<name> (me.wav, them.wav, meta.json) in a temporary folder that is deleted at the end; the
records are only read. Prints private speech: for the screen, never into the repository. Echo removal is off unless the options say
otherwise. Speaker models come from models/diarize; `--records-model parakeet-uk` needs models/parakeet-uk (tools/run_record.py).
"""
import argparse
import difflib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RECORDS = Path(os.environ["APPDATA"]) / "Movo" / "records"


def run(name: str, exe: Path, extra: str, out: Path) -> list[str]:
    d = out / name
    d.mkdir(parents=True)
    for f in ("me.wav", "them.wav", "meta.json"):
        if (RECORDS / name / f).exists():
            shutil.copy(RECORDS / name / f, d / f)
    m = ROOT / "models" / "diarize"
    t = time.time()
    r = subprocess.run([str(exe), "--record", str(d), "--keep-audio", "--drop-echo", "off", "--seg", str(m / "segmentation.onnx"), "--emb", str(m / "3dspeaker-campp-vox.onnx"),
                        *extra.split()], capture_output=True, text=True, encoding="utf-8", timeout=1800)
    if r.returncode:
        sys.exit(f"{exe.name} {extra}: exit {r.returncode} {r.stderr.strip()[-300:]}")
    lines = [s for s in (re.sub(r"<!--.*?-->", "", x).strip() for x in (d / "record.md").read_text(encoding="utf-8").splitlines()[1:]) if s]
    meta = json.loads((d / "meta.json").read_text(encoding="utf-8"))
    print(f"{extra or '(defaults)'}: {meta.get('model')}, {len(lines)} lines, {sum(len(x.split()) - 2 for x in lines)} words, {time.time() - t:.0f} s", flush=True)
    return lines


def main() -> int:
    p = argparse.ArgumentParser()
    p.add_argument("records", nargs="+")
    p.add_argument("--a", default="")
    p.add_argument("--b", default="")
    p.add_argument("--exe-a", type=Path, default=ROOT / "target/release/movo.exe")
    p.add_argument("--exe-b", type=Path, default=ROOT / "target/release/movo.exe")
    p.add_argument("--show", type=int, default=12)
    o = p.parse_args()
    for name in o.records:
        out = Path(tempfile.mkdtemp(prefix="movo-compare-pass-"))
        try:
            print("==", name)
            a, b = run(name, o.exe_a, o.a, out / "a"), run(name, o.exe_b, o.b, out / "b")
        finally:
            shutil.rmtree(out, ignore_errors=True)
        diff = [(a[i:j], b[k:n]) for t, i, j, k, n in difflib.SequenceMatcher(None, a, b, autojunk=False).get_opcodes() if t != "equal"]
        print(len(diff), "places differ")
        for x, y in diff[: o.show]:
            print("\n".join(["- " + s for s in x] + ["+ " + s for s in y]) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
