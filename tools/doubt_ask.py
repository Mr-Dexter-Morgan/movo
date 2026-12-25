"""Ask a local language model about the cards of doubt_cards.py: it answers for each gap by a fixed schema and never returns the sentence.

python -X utf8 tools/doubt_ask.py <record name> [...] --server <llama-server.exe> --model <file.gguf> [--terms "ACF Pro, лендос"]

Each card is asked twice, without the terms and with them (--terms), one sentence at a time; the sentence beside it only for a
gap at the edge. With --pick it only chooses between what was heard and the words that sound like it (terms are offered only where they do), gaps with
nothing alike are not asked, and the closest term by sound alone is printed beside. Prints the answers that change something; all of them go to <movo-compare>/doubts/<record>.answers.json (private).
The server runs on this computer only and is stopped at the end.
"""
import argparse
import json
import os
import socket
import subprocess
import sys
import time
import urllib.request
from difflib import SequenceMatcher
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
DOUBTS = Path(os.environ.get("MOVO_COMPARE_DIR", HERE.parent.parent / "movo-compare")) / "doubts"
RULES = """You check words that speech recognition was not sure of in a recorded conversation. The speakers mix Ukrainian, Russian and English, use slang and IT terms.
The sentence has numbered gaps. For each gap you get what was heard. Decide by the sound of what was heard and by the sentence:
- keep: what was heard fits, or is ordinary slang. Most gaps are right, so this is the usual answer.
- option: one of the offered words sounds like what was heard and fits the sentence better.
- own: what was heard is not a word or makes no sense here, and you know the word that sounds like it and fits. Give only the words for the gap.
- unknown: it is wrong, but you do not know the right word.
Never translate, never correct style or grammar, never change the language of a word."""

PICK = """You check speech recognition of a recorded conversation. The speakers mix Ukrainian, Russian and English, use slang and IT terms.
Each numbered gap of the sentence has a list of words that sound alike; the first is what was heard. Choose the one the speaker most likely said in this sentence.
When what was heard fits, choose it."""
ALIKE = 0.6


def alike(heard: str, word: str) -> float:
    """How close a word is to what was heard, or to a part of it."""
    from doubt_cards import sound
    parts = heard.split()
    spans = [sound(" ".join(parts[a:b])) for a in range(len(parts)) for b in range(a + 1, len(parts) + 1)]
    return max(SequenceMatcher(None, s, sound(word)).ratio() for s in spans)


def pick(url: str, card: dict, terms: list[str], only: bool = False) -> dict:
    offered = {str(g["n"]): list(dict.fromkeys([g["heard"], *(t for t in terms if alike(g["heard"], t) >= ALIKE), *([] if only else g["like"])])) for g in card["gaps"]}
    if only:  # a word of the vocabulary heard as it is written is not asked about
        offered = {n: words[:1] if words[0].lower() in {t.lower() for t in terms} else words for n, words in offered.items()}
    out = {str(g["n"]): {"do": "keep"} for g in card["gaps"]}
    asked = {n: words for n, words in offered.items() if len(words) > 1}
    if not asked:
        return out
    text = card["text"]
    for g in card["gaps"]:
        if str(g["n"]) not in asked:
            text = text.replace(f"[{g['n']}]", g["heard"])
    lines = ([f"Before: {card['before']}"] if "before" in card else []) + [f"Sentence: {text}"] + ([f"After: {card['after']}"] if "after" in card else [])
    lines += [f"Gap {n}: {' / '.join(words)}" for n, words in asked.items()]
    form = {"type": "object", "properties": {n: {"enum": words} for n, words in asked.items()}, "required": list(asked), "additionalProperties": False}
    for n, word in chat(url, PICK, "\n".join(lines), form).items():
        out[n] = {"do": "keep" if word == offered[n][0] else "option", "word": word}
    return out


def chat(url: str, rules: str, text: str, form: dict) -> dict:
    body = {"messages": [{"role": "system", "content": rules}, {"role": "user", "content": text}], "temperature": 0, "max_tokens": 400,
            "chat_template_kwargs": {"enable_thinking": False}, "response_format": {"type": "json_schema", "json_schema": {"name": "gaps", "strict": True, "schema": form}}}
    req = urllib.request.Request(url + "/v1/chat/completions", json.dumps(body).encode(), {"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=120) as r:
        return json.loads(json.load(r)["choices"][0]["message"]["content"])


def schema(card: dict, options: list[list[str]]) -> dict:
    gaps = {}
    for g, opts in zip(card["gaps"], options):
        kinds = [{"type": "object", "properties": {"do": {"const": k}}, "required": ["do"], "additionalProperties": False} for k in ("keep", "unknown")]
        kinds.append({"type": "object", "properties": {"do": {"const": "own"}, "word": {"type": "string", "minLength": 1, "maxLength": 40}}, "required": ["do", "word"], "additionalProperties": False})
        if opts:
            kinds.append({"type": "object", "properties": {"do": {"const": "option"}, "word": {"enum": opts}}, "required": ["do", "word"], "additionalProperties": False})
        gaps[str(g["n"])] = {"anyOf": kinds}
    return {"type": "object", "properties": gaps, "required": list(gaps), "additionalProperties": False}


def ask(url: str, card: dict, terms: list[str]) -> dict:
    options = [list(dict.fromkeys([*terms, *g["like"]])) for g in card["gaps"]]
    lines = [f"Before: {card['before']}"] if "before" in card else []
    lines.append(f"Sentence: {card['text']}")
    if "after" in card:
        lines.append(f"After: {card['after']}")
    lines += [f"Gap {g['n']}: heard «{g['heard']}»" + (f"; options: {', '.join(o)}" if o else "") for g, o in zip(card["gaps"], options)]
    return chat(url, RULES, "\n".join(lines), schema(card, options))


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("records", nargs="+")
    ap.add_argument("--server", type=Path, required=True)
    ap.add_argument("--model", type=Path, required=True)
    ap.add_argument("--terms", default="")
    ap.add_argument("--pick", action="store_true")
    ap.add_argument("--only-terms", action="store_true", help="with --pick: offer the terms alone, no words of the talk")
    o = ap.parse_args()
    terms = [t.strip() for t in o.terms.split(",") if t.strip()]
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    url = f"http://127.0.0.1:{port}"
    log = open(DOUBTS / "server.log", "w", encoding="utf-8")
    server = subprocess.Popen([o.server, "-m", o.model, "--host", "127.0.0.1", "--port", str(port), "-ngl", "99", "-c", "8192", "-np", "1", "--cache-ram", "0"], stdout=log, stderr=log)
    try:
        for _ in range(120):
            if server.poll() is not None:
                sys.exit("the server stopped, see doubts/server.log")
            try:
                urllib.request.urlopen(url + "/health", timeout=2).close()
                break
            except OSError:
                time.sleep(0.5)
        else:
            sys.exit("the server did not start in time")
        for name in o.records:
            cards = json.loads((DOUBTS / f"{name}.json").read_text(encoding="utf-8"))
            for arm, given in ([("terms alone", terms)] if o.only_terms else [("without terms", []), ("with terms", terms)][: 2 if terms else 1]):
                began, done = time.time(), {}
                for c in cards:
                    c.setdefault("answers", {})[arm] = pick(url, c, given, o.only_terms) if o.pick else ask(url, c, given)
                    for a in c["answers"][arm].values():
                        done[a["do"]] = done.get(a["do"], 0) + 1
                print(f"== {name}, {arm}: {done}, {time.time() - began:.0f} s")
            (DOUBTS / f"{name}{'.pick' if o.pick else ''}.answers.json").write_text(json.dumps(cards, ensure_ascii=False, indent=1), encoding="utf-8", newline="\n")
            for c in cards:
                said = [f"     [{g['n']}] {g['heard']}  =>  " + "  |  ".join(f"{c['answers'][arm][str(g['n'])]['do']} {c['answers'][arm][str(g['n'])].get('word', '')}".strip() for arm in c["answers"])
                        + (f"  |  by sound {max((alike(g['heard'], t), t) for t in terms)}" if o.pick and terms and max(alike(g["heard"], t) for t in terms) >= ALIKE else "")
                        for g in c["gaps"] if any(c["answers"][arm][str(g["n"])]["do"] != "keep" for arm in c["answers"]) or (o.only_terms and max(alike(g["heard"], t) for t in terms) >= ALIKE)]
                if said:
                    print(f"{int(c['at'] // 60)}:{c['at'] % 60:02.0f} {c['text'][:200]}", *said, sep="\n")
    finally:
        server.kill()
        server.wait()
        log.close()
    return 0


if __name__ == "__main__":
    sys.exit(main())
