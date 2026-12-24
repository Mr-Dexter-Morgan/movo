"""tinyasr by engines/tinyasr-cli (built; any python with numpy). Model: "model" (.tzf), "cli". It gets the whole stream and
cuts by itself."""
import subprocess
from pathlib import Path

OPTIONS = [{"key": "langs", "label": "Мови", "choices": [["uk", "українська"], ["uk-ru", "українська й російська"], ["uk-en", "українська й англійська"]]}]


def words(model: dict, options: dict, folder: Path, streams: dict):
    for n in streams:
        text = subprocess.run([model["cli"], model["model"], str(folder / f"{n}.wav"), "--lang", options["langs"].replace("-", ","), "--threads", str(model.get("threads", 4)), "--words"],
                              capture_output=True, encoding="utf-8", check=True).stdout
        out: list[list] = []
        for start, _, w in (l.split("\t") for l in text.splitlines()):
            if w[:1] == "+" and out:
                out[-1][1] += w[1:]
            else:
                out.append([float(start), w.lstrip("+")])
        yield n, out
