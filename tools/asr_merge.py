"""Parakeet and Whisper merged word by word on test calls, for a call directory of tools/asr_whisper.py's output.

python -X utf8 tools/asr_merge.py <results folder> <folder with <dialog>.jsonl of the stored models> [dialog ...]

Writes <results>/<dialog>.jsonl (parakeet-uk-int8, whisper-uk, tinyasr; for tools/asr_compare.py) and prints the WER of
the two merged: Parakeet's word stays unless Whisper's differs and is at least as sure as the threshold.
"""
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from asr_compare import GAP, align, edits, load  # noqa: E402
from check_record import words  # noqa: E402

SURE = [0, .5, .7, .8, .9, .95, .98, 1.01]


def sure_words(o: dict) -> list[tuple[str, float]]:
    """The line's words with how sure Whisper is of each: it cuts some words into pieces («будь», «-який»), so they come from
    the line's text, each with the least sure of its pieces."""
    sure = [q for t, q in o["words"] for _ in "".join(words(t))]
    out, k = [], 0
    for x in words(o["text"]):
        out.append((x, min(sure[k:k + len(x)], default=0)))
        k += len(x)
    return out


def main() -> int:
    out, stored, *dialogs = sys.argv[1:]
    dialogs = dialogs or ["uk-mixed", "uk-women", "uk-d2", "uk-d3", "uk-d4", "uk-d5"]
    total, vote, all_, swaps = 0, 0, dict.fromkeys(SURE, 0), dict.fromkeys(SURE, 0)
    for d in dialogs:
        old = Path(stored, f"{d}.jsonl").read_text(encoding="utf-8").splitlines()
        new = Path(out, f"{d}-whisper-uk.jsonl").read_text(encoding="utf-8").splitlines()
        of = lambda m: [x for x in old if json.loads(x)["model"] == m]
        both = Path(out, f"{d}.jsonl")
        both.write_text("\n".join(of("parakeet-uk-int8") + new + of("tinyasr")) + "\n", encoding="utf-8", newline="\n")
        refs, hyp, _ = load(Path("samples/dialog", d), both)
        every = lambda m: [x for i in range(len(refs)) for x in hyp[m].get(i, [])]
        ref = [x for r in refs for x in r]
        total += len(ref)
        # over the whole call: Whisper's times put words at a line's edge into the neighbour (0.159 by lines, 0.090 whole)
        w = [x for o in map(json.loads, new) for x in sure_words(o)]
        net = align([[x] for x in every("parakeet-uk-int8")], [x for x, _ in w])
        for th in SURE:
            said, k = [], 0
            for a, b in net:
                q = 0
                if b is not GAP:
                    q, k = w[k][1], k + 1
                pick = b if b is not GAP and q >= th else a
                swaps[th] += pick != a
                if pick is not GAP:
                    said.append(pick)
            all_[th] += edits(ref, said)
        two = [b if b == c else a for a, b, c in align([list(r) for r in net], every("tinyasr"))]
        vote += edits(ref, [x for x in two if x is not GAP])
    print("Whisper's word taken when it is this sure: WER (words changed)")
    for th in SURE:
        print(f"  {th}: {all_[th] / total:.3f} ({swaps[th]})")
    print(f"Parakeet's word unless Whisper and tinyasr agree on another: {vote / total:.3f}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
