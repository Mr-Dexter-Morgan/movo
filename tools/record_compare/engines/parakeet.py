"""Parakeet int8 on the processor (python with sherpa-onnx + numpy). Model: "model" (folder). Cut: every line of the
record alone, as Movo does now; or pieces of at most so many seconds, cut
in the quietest place of their last third. The exported model has places for 5000 steps of 80 ms: past 400 s it fails."""
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
R = 16000
OPTIONS = [{"key": "cut", "label": "Шматки", "choices": [["lines", "кожна репліка, як зараз у Movo"], ["10", "до 10 с"], ["20", "до 20 с"], ["30", "до 30 с"],
                                                             ["60", "до 60 с"], ["120", "до 2 хв"], ["240", "до 4 хв"], ["390", "до 6,5 хв, найбільше"]]}]


def quiet_cuts(x, most: float) -> list[tuple[float, float]]:
    """Pieces of at most `most` seconds that cover x, cut in the quietest 0.3 s of the last third."""
    import numpy as np

    hop = R // 50
    level = np.sqrt(np.add.reduceat(x * x, np.arange(0, len(x), hop)) / hop)
    calm = np.convolve(level, np.ones(15) / 15, "same")
    out, a, size = [], 0, int(most * 50)
    while len(level) - a > size:
        near = a + size * 2 // 3
        b = near + int(np.argmin(calm[near:a + size]))
        out.append((a / 50, b / 50))
        a = b
    return out + [(a / 50, len(x) / R)]


def words(model: dict, options: dict, folder: Path, streams: dict):
    from asr_cuts import TIMED, hear, recognizer

    rec = recognizer(Path(model["model"]), model.get("threads", 4))
    cut = options["cut"]
    lines = TIMED.findall((folder / "record.md").read_text(encoding="utf-8")) if cut == "lines" else []
    for n, x in streams.items():
        if cut == "lines":
            pieces = [(int(s) / 1000, int(e) / 1000) for s, e, who, _ in lines if (who == "Я") == (n == "me")]
        else:
            pieces = quiet_cuts(x, float(cut))
        yield n, [[t, w] for p in pieces for t, w in hear(rec, x, *p)]
