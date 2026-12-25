"""Cards of the words Parakeet itself is not sure of: the sentence with gaps, what was heard, words like it from the same talk.

<python with sherpa-onnx + numpy> -X utf8 tools/doubt_cards.py <record name> [...] --model <int8 Parakeet folder> [--sure 0.5] [--near 0.7] [--threads 4]

Certainty of a word is that of its least sure token with a letter or a digit (doubt about a comma is no doubt about the word).
A gap at the edge of a sentence brings the sentence next to it. Reads the records only; the cards go to
<movo-compare>/doubts/<record>.json (private, outside the repository: tools/record_compare/store.py names the folder).
"""
import argparse
import json
import math
import os
import re
import sys
import time
from difflib import SequenceMatcher
from pathlib import Path

import numpy as np

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE / "record_compare"), str(HERE / "record_compare" / "engines")]
from asr_cuts import recognizer  # noqa: E402
from asr_transformers import read_wav  # noqa: E402
from cuts import quiet  # noqa: E402

R = 16000
MOVO = Path(os.environ["APPDATA"]) / "Movo"
OUT = Path(os.environ.get("MOVO_COMPARE_DIR", HERE.parent.parent / "movo-compare")) / "doubts"
PAUSE_S = 1.0
KNOWN = 0.8  # a word at least this sure may be offered for another
LIKE = 0.6  # and at least this alike by letters
LATIN = [("shch", "щ"), ("sh", "ш"), ("ch", "ч"), ("th", "т"), ("ph", "ф"), ("oo", "у"), ("ee", "і"), ("ck", "к"), ("w", "в"), ("x", "кс")]
LETTERS = dict(zip("abcdefghijklmnopqrstuvyz", "абкдефгхіжклмнопкрстувиз"))


def sound(word: str) -> str:
    """Letters of a word as it sounds, roughly: Latin in Cyrillic, alike vowels one."""
    w = re.sub(r"[\W\d_]", "", word.lower())
    for a, b in LATIN:
        w = w.replace(a, b)
    w = "".join(LETTERS.get(c, c) for c in w)
    return w.translate(str.maketrans({"ы": "и", "і": "и", "ї": "и", "й": "и", "э": "е", "є": "е", "ё": "е", "ґ": "г", "ь": None, "ъ": None}))


def louder(x: np.ndarray) -> np.ndarray:
    level = np.sqrt(np.add.reduceat(x * x, np.arange(0, len(x), 320)) / 320)
    level = np.sort(level[level > 0.0005])
    return x * float(np.clip(0.08 / level[int((len(level) - 1) * 0.95)], 1, 32)) if len(level) else x


def said(rec, x: np.ndarray) -> list[dict]:
    out: list[dict] = []
    for a, b in quiet(x, 60.0):
        s = rec.create_stream()
        s.accept_waveform(R, x[int(a * R):int(b * R)])
        rec.decode_stream(s)
        for tok, t, p in zip(s.result.tokens, s.result.timestamps, s.result.ys_log_probs):
            if tok[:1] == " " or not out:
                out.append({"at": a + t, "text": tok.strip(), "sure": 1.0, "mark": 1.0})
            else:
                out[-1]["text"] += tok
            key = "sure" if re.search(r"\w", tok) else "mark"
            out[-1][key] = min(out[-1][key], math.exp(p))
    return [w for w in out if re.search(r"\w", w["text"])]


def sentences(words: list[dict]) -> list[list[dict]]:
    out: list[list[dict]] = [[]]
    for w in words:
        if out[-1] and (w["at"] - out[-1][-1]["at"] > PAUSE_S + 1 or out[-1][-1]["text"][-1] in ".?!…"):
            out.append([])
        out[-1].append(w)
    return out


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("records", nargs="+")
    ap.add_argument("--model", type=Path, required=True)
    ap.add_argument("--sure", type=float, default=0.5)
    ap.add_argument("--near", type=float, default=0.7, help="a word beside a doubtful one joins its gap when less sure than this")
    ap.add_argument("--threads", type=int, default=4)
    o = ap.parse_args()
    rec = recognizer(o.model, o.threads)
    own: list[str] = []
    if (MOVO / "replacements.json").exists():
        own = re.findall(r'"(?:to|with|write|written)"\s*:\s*"([^"]+)"', (MOVO / "replacements.json").read_text(encoding="utf-8"))
    OUT.mkdir(parents=True, exist_ok=True)
    for name in o.records:
        began = time.time()
        tracks = {t: said(rec, louder(read_wav(MOVO / "records" / name / f"{t}.wav"))) for t in ("me", "them")}
        every = [w for t in tracks.values() for w in t]
        known: dict[str, int] = {}
        for w in every:
            if w["sure"] >= KNOWN:
                k = w["text"].strip(".,?!…:;\"«»()-")
                known[k] = known.get(k, 0) + 1
        cards = []
        for track, words in tracks.items():
            rows = sentences(words)
            for i, row in enumerate(rows):
                gaps = [k for k, w in enumerate(row) if w["sure"] < o.sure]
                if not gaps:
                    continue
                spans: list[list[int]] = []
                for k in sorted({j for k in gaps for j in (k - 1, k, k + 1) if j in gaps or (0 <= j < len(row) and row[j]["sure"] < o.near)}):
                    if spans and spans[-1][-1] == k - 1 and row[k - 1]["text"][-1].isalnum():
                        spans[-1].append(k)
                    else:
                        spans.append([k])
                text, last = [], 0
                for n, span in enumerate(spans, 1):
                    end = re.search(r"\W*$", row[span[-1]]["text"]).group()
                    text += [w["text"] for w in row[last:span[0]]] + [f"[{n}]{end}"]
                    last = span[-1] + 1
                text += [w["text"] for w in row[last:]]
                card = {"track": track, "at": round(row[0]["at"], 1), "text": " ".join(text), "gaps": []}
                if spans[0][0] == 0 and i:
                    card["before"] = " ".join(w["text"] for w in rows[i - 1])
                if spans[-1][-1] == len(row) - 1 and i + 1 < len(rows):
                    card["after"] = " ".join(w["text"] for w in rows[i + 1])
                for n, span in enumerate(spans, 1):
                    heard = " ".join(row[k]["text"] for k in span).strip(".,?!…:;\"«»()-")
                    s = sound(heard)
                    like = sorted(((SequenceMatcher(None, s, sound(c)).ratio(), c) for c in {*known, *own} if len(s) > 3 and len(sound(c)) > 3 and c.lower() != heard.lower()), reverse=True)
                    card["gaps"].append({"n": n, "heard": heard, "sure": round(min(row[k]["sure"] for k in span), 2), "like": [c for r, c in like if r >= LIKE][:4]})
                cards.append(card)
        cards.sort(key=lambda c: c["at"])
        (OUT / f"{name}.json").write_text(json.dumps(cards, ensure_ascii=False, indent=1), encoding="utf-8", newline="\n")
        count = lambda f: [sum(f(w) < s for w in every) for s in (0.4, 0.5, 0.6, 0.7)]
        print(f"== {name}: {len(every)} words, {time.time() - began:.0f} s; under 0.4/0.5/0.6/0.7 with marks {count(lambda w: min(w['sure'], w['mark']))}, without {count(lambda w: w['sure'])}; cards {len(cards)}")
        for c in cards:
            print(f"{int(c['at'] // 60)}:{c['at'] % 60:02.0f} {'Я' if c['track'] == 'me' else 'Вони'}: {c['text'][:260]}" + (" <+" if "before" in c else "") + (" +>" if "after" in c else ""))
            print("     " + "; ".join(f"[{g['n']}] {g['heard']} {g['sure']}" + (f" ~ {', '.join(g['like'])}" if g["like"] else "") for g in c["gaps"]))
    return 0


if __name__ == "__main__":
    sys.exit(main())
