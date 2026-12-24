"""Parakeet int8 on the processor (python with sherpa-onnx + numpy). Model: "model" (folder). Cut: every line of the
record alone, as Movo does now; or pieces of at most so many seconds, cut
in the quietest place of their last third. The exported model has places for 5000 steps of 80 ms: past 400 s it fails."""
import sys
from pathlib import Path

from . import cuts

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
OPTIONS = [cuts.option(["lines", "10", "20", "30", "60", "120", "240", "390"])]


def words(model: dict, options: dict, folder: Path, streams: dict):
    from asr_cuts import hear, recognizer

    rec = recognizer(Path(model["model"]), model.get("threads", 4))
    cut = options["cut"]
    for n, x in streams.items():
        pieces = cuts.of(cut, x, n, folder)
        yield n, [[t, w] for p in pieces for t, w in hear(rec, x, *p)]
