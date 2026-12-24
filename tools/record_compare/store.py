"""Where the comparison page keeps its things, and how two texts of one record are put side by side.

Data (texts of private calls, the marks) stay outside the repository: MOVO_COMPARE_DIR, else `movo-compare` beside the repository.
  models.json                  {"<model id>": {"name", "engine", "python", "mem_mb", "gpu_mb" (video card only), ...what the engine takes}}
  variants/<record>/<id>.json  {"name", "secs", "words": {"me"|"them": [[start s, word], ...]}}
  marks/<record>.json          [{stream, a, b, before, after, left, right, verdict, truths}]
Records are only read: MOVO_RECORDS_DIR, else %APPDATA%/Movo/records.
"""
import bisect
import importlib
import json
import os
import re
import sys
import wave
from pathlib import Path

STREAMS = ("me", "them")


def records_dir() -> Path:
    return Path(os.environ.get("MOVO_RECORDS_DIR") or Path(os.environ["APPDATA"], "Movo", "records"))


def data_dir() -> Path:
    return Path(os.environ.get("MOVO_COMPARE_DIR") or Path(__file__).resolve().parents[3] / "movo-compare")


def record(rid: str) -> Path:
    """The folder of a record; only a name that is in the list, never a path."""
    if not re.fullmatch(r"[0-9_-]+", rid) or not (records_dir() / rid).is_dir():
        sys.exit(f"no such record: {rid}")
    return records_dir() / rid


def lines(rid: str) -> dict[str, list[float]]:
    """When the lines of the record begin, by stream."""
    out: dict[str, list[float]] = {n: [] for n in STREAMS}
    for t, who in re.findall(r"<!-- movo-time (\d+) \d+ -->\r?\n`[\d:]+` \*\*(.+?):", (record(rid) / "record.md").read_text(encoding="utf-8")):
        out["me" if who == "Я" else "them"].append(int(t) / 1000)
    return {n: sorted(t) for n, t in out.items()}


def models() -> dict:
    return read(data_dir() / "models.json", {})


def engine(model: dict):
    return importlib.import_module(f"engines.{model['engine']}")


def text(tid: str) -> tuple[dict, dict, str]:
    """The model, the options and the shown name of a text id; KeyError when there is none like it."""
    mid, *values = tid.split("_")
    model = models()[mid]
    asked = engine(model).OPTIONS
    if len(values) != len(asked) or any(v not in dict(o["choices"]) for o, v in zip(asked, values)):
        raise KeyError(tid)
    said = ", ".join(f"{o['label'].lower()}: {dict(o['choices'])[v]}" for o, v in zip(asked, values))
    return model, {o["key"]: v for o, v in zip(asked, values)}, model["name"] + (f" ({said})" if said else "")


def sound(path: Path):
    import numpy as np

    with wave.open(str(path), "rb") as w:
        if (w.getframerate(), w.getnchannels(), w.getsampwidth()) != (16000, 1, 2):
            sys.exit(f"{path}: needs 16 kHz mono 16-bit")
        return np.frombuffer(w.readframes(w.getnframes()), dtype="<i2").astype(np.float32) / 32768.0


def read(path: Path, other):
    return json.loads(path.read_text(encoding="utf-8")) if path.exists() else other


def write(path: Path, what) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    new = path.with_suffix(".new")
    new.write_text(json.dumps(what, ensure_ascii=False, indent=1), encoding="utf-8", newline="\n")
    os.replace(new, path)


def plain(word: str) -> str:
    """A word as it is compared: no case, no marks around or apostrophes inside."""
    return re.sub(r"[\W_]+", "", word.lower())


def spoken(words: list) -> list:
    return [[t, w, plain(w)] for t, w in words if plain(w)]


def align(l: list, r: list) -> list[tuple]:
    """Pairs (left word or None, right word or None): fewest differences, only words near in time meet."""
    NEAR = 8.0
    back: list[dict] = []
    prev = {0: 0.0}
    start = 0
    for j in range(1, len(r) + 1):
        if not l or r[j - 1][0] > l[0][0] + NEAR:
            break
        prev[j] = float(j)
    big = 1e9
    rows = [prev]
    for i, x in enumerate(l, 1):
        while start < len(r) and r[start][0] < x[0] - NEAR:
            start += 1
        cur, how = {}, {}
        j = start
        while j <= len(r) and (j <= start + 1 or r[j - 1][0] <= x[0] + NEAR):
            up = prev.get(j, big) + 1
            left = cur.get(j - 1, big) + 1
            pair = big
            if j:
                y = r[j - 1]
                pair = prev.get(j - 1, big) + (0 if x[2] == y[2] else 1.1) + abs(x[0] - y[0]) / 100
            best = min(up, left, pair)
            if j == start and best >= big:  # every earlier right word stands alone
                k = max(prev)
                best = prev[k] + (j - k) + 1 if k <= j else big
                how[j] = ("gap", k)
            else:
                how[j] = "pair" if best == pair else "up" if best == up else "left"
            cur[j] = best
            j += 1
        rows.append(cur)
        back.append(how)
        prev = cur
    out = []
    i, j = len(l), len(r)
    while i and j not in back[i - 1]:
        out.append((None, r[j - 1]))
        j -= 1
    while i:
        h = back[i - 1].get(j)
        if h == "pair":
            out.append((l[i - 1], r[j - 1]))
            i, j = i - 1, j - 1
        elif h == "left":
            out.append((None, r[j - 1]))
            j -= 1
        elif h == "up":
            out.append((l[i - 1], None))
            i -= 1
        else:
            out.append((l[i - 1], None))
            i -= 1
            for _ in range(j - h[1]):
                out.append((None, r[j - 1]))
                j -= 1
    out += [(None, y) for y in reversed(r[:j])]
    return out[::-1]


def rows(l: list, r: list, stream: str, starts: list[float]) -> tuple[list, list]:
    """Rows to show and the places that differ. A row is a line of the record: [its start, left parts, right parts], a part
    [text, number of the place or None]. A word stands in the row of its own time, so a side does not move when the other is changed;
    a place may go over several rows."""
    pairs = align(spoken(l), spoken(r))
    same = [bool(x and y and x[2] == y[2]) for x, y in pairs]
    for i in range(1, len(pairs) - 1):  # one agreed word between two differences belongs to them
        if same[i] and not same[i - 1] and not same[i + 1]:
            same[i] = False
    at = lambda p: min(w[0] for w in p if w)
    text = lambda ps, k: " ".join(p[k][1] for p in ps if p[k])
    row = lambda t: max(bisect.bisect_right(starts, t + 0.3) - 1, 0)
    places, of = [], []
    i = 0
    while i < len(pairs):
        j = i + 1
        if not same[i]:
            while j < len(pairs) and not same[j]:
                j += 1
            part = pairs[i:j]
            end = at(pairs[j]) if j < len(pairs) else at(part[-1]) + 1
            places.append({"stream": stream, "a": min(at(p) for p in part), "b": round(min(end, max(at(p) for p in part) + 1.5), 2),
                           "left": text(part, 0), "right": text(part, 1), "before": text(pairs[max(i - 2, 0):i], 0), "after": text(pairs[j:j + 2], 0)})
        of += [None if same[i] else len(places) - 1] * (j - i)
        i = j
    out = [[t, [], []] for t in starts or [0.0]]
    for side in (0, 1):
        now, empty = 0, set()
        for n, (pair, place) in enumerate(zip(pairs, of)):
            word = pair[side]
            if word:
                now = max(now, row(word[0]))
            elif place is None or places[place][("left", "right")[side]] or place in empty:
                continue
            else:  # nothing said on this side: its sign stands between the words around it
                empty.add(place)
                after = next((p[side] for p in pairs[n:] if p[side]), None)
                now = max(now, min(row(places[place]["a"]), row(after[0]) if after else len(out) - 1))
            parts = out[now][1 + side]
            if parts and parts[-1][1] == place:
                parts[-1][0] += " " + word[1]
            else:
                parts.append([word[1] if word else "", place])
    return [o for o in out if o[1] or o[2]], places


def says(words: list, mark: dict) -> bool:
    """Whether a text has, near the mark's time, one of its right readings between the same words."""
    near = [p for t, _, p in spoken(words) if mark["a"] - 4 <= t <= mark["b"] + 4]
    ends = [[plain(w) for w in mark[k].split()] for k in ("before", "after")]
    for truth in mark["truths"]:
        want = ends[0][-1:] + [p for p in map(plain, truth.split()) if p] + ends[1][:1]
        if any(near[i:i + len(want)] == want for i in range(len(near) - len(want) + 1)):
            return True
    return False


def same_place(m: dict, p: dict) -> bool:
    """A mark is of this place when both readings are the same words, whichever side they stand on now, at the same time."""
    of = lambda d: {" ".join(filter(None, map(plain, d[k].split()))) for k in ("left", "right")}
    return abs(m["a"] - p["a"]) < 1.5 and of(m) == of(p)
