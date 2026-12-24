"""Does the way speech is cut before recognition change the text? Parakeet (sherpa-onnx, processor) on differently cut test calls.

<python with sherpa-onnx + numpy> -X utf8 tools/asr_cuts.py --model <int8 Parakeet folder> [--variants now,pad0.3,pack20,...] [dialog ...]

The pieces come from the times of Movo's own record of the call (.superpowers/record-runs/<dialog>.md of tools/run_record.py):
  now        every line of the record alone, as the pass gives it to the model
  padX       the same with X seconds of sound more on each side
  packN      neighbouring lines and the pauses between them together, up to N seconds; the words then go to the lines by time
Prints for each: the WER over whole calls, the WER with every word under the right person (best match of the found and the true
ones), the recognition time.
"""
import argparse
import itertools
import re
import sys
import time
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
from asr_compare import edits  # noqa: E402
from asr_transformers import read_wav  # noqa: E402
from check_record import words  # noqa: E402

TIMED = re.compile(r"<!-- movo-time (\d+) (\d+) -->\r?\n`[\d:]+` \*\*(.+?):\*\* (.+)")
R = 16000
LATE = 0.5  # the model tells a word before it is heard whole: best of -0.1..1.0 on six calls, by person


def recognizer(folder: Path, threads: int = 4):
    import sherpa_onnx

    f = lambda n: str(folder / n)
    return sherpa_onnx.OfflineRecognizer.from_transducer(encoder=f("encoder.int8.onnx"), decoder=f("decoder.int8.onnx"), joiner=f("joiner.int8.onnx"),
                                                         tokens=f("tokens.txt"), num_threads=threads, model_type="nemo_transducer", decoding_method="greedy_search")


def hear(rec, x: np.ndarray, a: float, b: float) -> list[tuple[float, str]]:
    """The written words of x between a and b seconds with their start times in x."""
    a = max(a, 0.0)
    s = rec.create_stream()
    s.accept_waveform(R, x[int(a * R):int(b * R)])
    rec.decode_stream(s)
    out: list[list] = []
    for tok, t in zip(s.result.tokens, s.result.timestamps):
        if tok[:1] in " \u2581" or not out:
            out.append([a + t, tok.strip(" \u2581")])
        else:
            out[-1][1] += tok
    return [(t, w) for t, w in out if w]


def pack(lines: list, most: float) -> list[list[int]]:
    """Neighbouring lines together while the whole lasts at most `most` seconds."""
    out: list[list[int]] = []
    for i, (a, b, *_ ) in enumerate(lines):
        if out and max(b, max(lines[k][1] for k in out[-1])) - lines[out[-1][0]][0] <= most:
            out[-1].append(i)
        else:
            out.append([i])
    return out


def texts(rec, x: np.ndarray, lines: list, how: str) -> list[str]:
    """The text of every line, recognized in pieces cut as `how` says."""
    if how == "now" or how.startswith("pad"):
        pad = float(how[3:] or 0) if how != "now" else 0.0
        return [" ".join(w for _, w in hear(rec, x, a - pad, b + pad)) for a, b, *_ in lines]
    said: list[list[str]] = [[] for _ in lines]
    for group in pack(lines, float(how[4:])):
        a, b = lines[group[0]][0], max(lines[k][1] for k in group)
        for t, w in hear(rec, x, a - 0.2, b + 0.2):
            said[min(group, key=lambda k: max(lines[k][0] - t - LATE, t + LATE - lines[k][1], 0))].append(w)
    return [" ".join(s) for s in said]


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("dialogs", nargs="*")
    ap.add_argument("--model", type=Path, required=True)
    ap.add_argument("--variants", default="now,pad0.2,pad0.5,pack10,pack20,pack30")
    a = ap.parse_args()
    rec = recognizer(a.model)
    calls = []
    for d in a.dialogs or ["uk-mixed", "uk-women", "uk-d2", "uk-d3", "uk-d4", "uk-d5"]:
        truth = [f for f in (l.split("\t") for l in Path("samples/dialog", d, "truth.tsv").read_text(encoding="utf-8").splitlines()) if len(f) >= 4 and f[2] != "me"]
        lines = [(int(s) / 1000, int(e) / 1000, who) for s, e, who, _ in TIMED.findall(Path(".superpowers/record-runs", f"{d}.md").read_text(encoding="utf-8")) if who != "Я"]
        calls.append((read_wav(Path("samples/dialog", d, "them.wav")), lines, truth))
    for how in a.variants.split(","):
        n = plain = by = 0
        began = time.perf_counter()
        for x, lines, truth in calls:
            said = texts(rec, x, lines, how)
            ref = [w for f in truth for w in words(f[3])]
            n += len(ref)
            plain += edits(ref, [w for s in said for w in words(s)])
            true, found = sorted({f[2] for f in truth}), sorted({l[2] for l in lines})
            of = lambda rows, k, name, at: [w for r in rows if r[k] == name for w in words(r[at])]
            rows = [(l[2], s) for l, s in zip(lines, said)]
            cost = {(t, p): edits(of(truth, 2, t, 3), of(rows, 0, p, 1)) for t in true for p in found + [None]}
            found += [None] * max(len(true) - len(found), 0)
            by += min(sum(cost[t, p] for t, p in zip(true, order)) + sum(len(of(rows, 0, p, 1)) for p in set(found) - set(order) if p) for order in itertools.permutations(found, len(true)))
        print(f"{how}: WER {plain / n:.3f}, by person {by / n:.3f}, {time.perf_counter() - began:.0f} s", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
