"""Makes one text of one record, for the comparison page. The page starts it; by hand:

<python of the model> -X utf8 tools/record_compare/texts.py <record id> <text id>

A text id is a model of <data>/models.json and a value for each option of its engine: parakeet_60, whisper_keep_mind. The engine is
a module of engines/: OPTIONS (key, label, choices; no heavy import on top) and words(model, options, record folder, streams) that
yields (stream, [[start s, word], ...]). Reads the record where it is, writes <data>/variants/<record id>/<text id>.json.
"""
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import store  # noqa: E402


def main() -> int:
    rid, tid = sys.argv[1:3]
    folder = store.record(rid)
    model, options, name = store.text(tid)
    streams = {n: store.sound(folder / f"{n}.wav") for n in store.STREAMS if (folder / f"{n}.wav").exists()}
    began = time.perf_counter()
    words = {n: [[round(float(t), 2), w] for t, w in ws if w] for n, ws in store.engine(model).words(model, options, folder, streams)}
    secs = round(time.perf_counter() - began, 1)
    store.write(store.data_dir() / "variants" / rid / f"{tid}.json", {"name": name, "secs": secs, "words": words})
    print(tid, {n: len(w) for n, w in words.items()}, "words", secs, "s with loading")
    return 0


if __name__ == "__main__":
    sys.exit(main())
