"""Recognizes every line of the other side of test calls with a CTranslate2 Whisper, for tools/asr_compare.py, in the JSON
lines of tools/asr_transformers.py, with each word's probability. The whole call is read at once (its own speech detector
on) and the words given to the lines by time: a short line alone makes it invent words in the silence after it
(«дякую дякую»), WER 0.301 against what this gives.

<python with faster-whisper> -X utf8 tools/asr_whisper.py --model <folder> --out <folder> <dialog dir>...
    [--name whisper-uk] [--device cuda|cpu]

Writes <out>/<dialog>-<name>.jsonl. The Python of whisper-local has faster-whisper; this repository's own .venv has not.
"""
import argparse
import json
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from asr_transformers import lines, read_wav  # noqa: E402


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("dialogs", nargs="+")
    ap.add_argument("--model", required=True)
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--name", default="whisper-uk")
    ap.add_argument("--device", default="cuda")
    a = ap.parse_args()
    from faster_whisper import WhisperModel

    m = WhisperModel(a.model, device=a.device, compute_type="int8_float16" if a.device == "cuda" else "int8", cpu_threads=4)
    a.out.mkdir(parents=True, exist_ok=True)
    for dialog in map(Path, a.dialogs):
        at = lines(dialog)
        t = time.perf_counter()
        said = [w for g in m.transcribe(read_wav(dialog / "them.wav"), language="uk", beam_size=5, vad_filter=True, condition_on_previous_text=False, word_timestamps=True)[0] for w in g.words]
        secs, of = time.perf_counter() - t, [[] for _ in at]
        for w in said:
            mid = (w.start + w.end) / 2
            of[min(range(len(at)), key=lambda i: max(at[i][0] - mid, mid - at[i][0] - at[i][1], 0))].append(w)
        with open(a.out / f"{dialog.name}-{a.name}.jsonl", "w", encoding="utf-8", newline="\n") as o:
            for i, (s, d) in enumerate(at):
                o.write(json.dumps({"line": i, "start": round(s, 3), "dur": round(d, 3), "model": a.name, "secs": round(secs / len(at), 3),
                                    "text": "".join(w.word for w in of[i]).strip(), "words": [[w.word.strip(), round(w.probability, 3)] for w in of[i]]}, ensure_ascii=False) + "\n")
        print(dialog.name, "done", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
