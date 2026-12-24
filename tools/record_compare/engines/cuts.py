"""How the sound is cut for a model that takes pieces."""
import re

R = 16000
SAID = {"lines": "кожна репліка, як зараз у Movo", "10": "до 10 с", "20": "до 20 с", "30": "до 30 с", "60": "до 60 с", "120": "до 2 хв", "240": "до 4 хв",
        "390": "до 6,5 хв", "720": "до 12 хв"}


def option(which: list[str]) -> dict:
    return {"key": "cut", "label": "Шматки", "choices": [[k, SAID[k]] for k in which]}


def quiet(x, most: float) -> list[tuple[float, float]]:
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


def of(cut: str, x, stream: str, folder) -> list[tuple[float, float]]:
    """The pieces of a stream, seconds: the lines of the record, or pieces of at most so many seconds."""
    if cut != "lines":
        return quiet(x, float(cut))
    lines = re.findall(r"<!-- movo-time (\d+) (\d+) -->\r?\n`[\d:]+` \*\*(.+?):", (folder / "record.md").read_text(encoding="utf-8"))
    if not lines:
        raise SystemExit("Старий запис без часу реплік: оберіть іншу довжину шматків")
    return [(int(a) / 1000, int(b) / 1000) for a, b, who in lines if (who == "Я") == (stream == "me")]
