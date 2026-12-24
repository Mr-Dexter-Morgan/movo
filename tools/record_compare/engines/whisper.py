"""CTranslate2 Whisper on the video card (python with faster-whisper). Model: "model" (folder)."""
from pathlib import Path

OPTIONS = [{"key": "silence", "label": "Тиша", "choices": [["cut", "вирізати"], ["keep", "лишити"]]},
           {"key": "before", "label": "Попередній текст", "choices": [["forget", "не враховувати"], ["mind", "враховувати"]]}]


def words(model: dict, options: dict, folder: Path, streams: dict):
    from faster_whisper import WhisperModel

    m = WhisperModel(model["model"], device="cuda", compute_type="int8_float16", cpu_threads=model.get("threads", 4))
    for n, x in streams.items():
        said = m.transcribe(x, language="uk", beam_size=5, word_timestamps=True,
                            vad_filter=options["silence"] == "cut", condition_on_previous_text=options["before"] == "mind")[0]
        out: list[list] = []
        for w in (w for g in said for w in g.words):
            if w.word[:1] == " " or not out:
                out.append([w.start, w.word.strip()])
            else:
                out[-1][1] += w.word
        yield n, out
