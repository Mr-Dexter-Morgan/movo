"""Who speaks when by NVIDIA Nemotron-3-Diarization: scored on the labelled test calls, or on any 16 kHz WAV.

F:/Work/whisper-local/.venv/Scripts/python.exe -X utf8 tools/diarize_nemotron.py [--device cuda|cpu] [--threads 4] [--calls]
    [--wav a.wav …] [--out <folder for .rttm>]

--calls: the six dialogs' other side and three VoxConverse files; DER (collar 0.25 s, tools/check_diarize.py) and speakers.
--wav: speakers, seconds of each and time taken. Model folder: MODEL below. The whole file is given at once, as its
makers' offline example does. Prints no speech, only times.
"""
import argparse
import sys
import time
import wave
from pathlib import Path

import numpy as np
import torch
from transformers import AutoModelForAudioFrameClassification, AutoProcessor

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tools"))
from check_diarize import der, read_rttm  # noqa: E402

MODEL = "F:/Models/stt/nemotron-3-diarization"
DIALOGS = ("uk-mixed", "uk-women", "uk-d2", "uk-d3", "uk-d4", "uk-d5")
VOX = ("iabca", "mxdpo", "vgaez")


def read(p: Path) -> np.ndarray:
    with wave.open(str(p)) as w:
        assert w.getframerate() == 16000 and w.getnchannels() == 1, f"{p}: not 16 kHz mono"
        return np.frombuffer(w.readframes(w.getnframes()), np.int16).astype(np.float32) / 32768


def main() -> int:
    a = argparse.ArgumentParser()
    a.add_argument("--device", default="cuda")
    a.add_argument("--threads", type=int, default=4)
    a.add_argument("--calls", action="store_true")
    a.add_argument("--wav", nargs="*", type=Path, default=[])
    a.add_argument("--out", type=Path)
    o = a.parse_args()
    torch.set_num_threads(o.threads)
    t = time.time()
    proc = AutoProcessor.from_pretrained(MODEL)
    model = AutoModelForAudioFrameClassification.from_pretrained(MODEL, dtype=torch.float32).to(o.device).eval()
    print(f"loaded {time.time() - t:.1f} s, {o.device}", flush=True)

    def turns(p: Path):
        x = read(p)
        t = time.time()
        i = proc(x, sampling_rate=16000).to(model.device, dtype=model.dtype)
        with torch.inference_mode():
            logits = model(**i).logits
        seg = proc.extract_speaker_dict(logits, i.attention_mask)[0]
        out = [(float(s["Start"]), float(s["End"]), f"s{s['Speaker']}") for s in seg]
        if o.out:
            o.out.mkdir(parents=True, exist_ok=True)
            name = f"{p.parent.name}-{p.stem}"
            (o.out / f"{name}.rttm").write_text("".join(f"SPEAKER {name} 1 {s:.3f} {e - s:.3f} <NA> <NA> {w} <NA> <NA>\n" for s, e, w in out), encoding="utf-8")
        return out, len(x) / 16000, time.time() - t

    if o.calls:
        for group, files in (
            ("dialogs", [(n, ROOT / "samples/dialog" / n / "them.wav", ROOT / "samples/dialog" / n / "truth.rttm") for n in DIALOGS]),
            ("vox", [(n, ROOT / "samples/datasets/voxconverse" / f"{n}.wav", ROOT / "samples/datasets/voxconverse" / f"{n}.rttm") for n in VOX]),
        ):
            sums = []
            for name, wav, ref in files:
                hyp, secs, took = turns(wav)
                d = der([r for r in read_rttm(str(ref)) if r[2] != "me"], hyp)
                sums.append(d["der"])
                print(f"{name:9} {secs:6.0f} s in {took:5.1f} s", {k: round(v, 3) if isinstance(v, float) else v for k, v in d.items()}, flush=True)
            print(f"{group}: mean DER {sum(sums) / len(sums):.3f}", flush=True)
    for wav in o.wav:
        hyp, secs, took = turns(wav)
        who: dict[str, float] = {}
        for s, e, w in hyp:
            who[w] = who.get(w, 0) + e - s
        print(wav.parent.name, wav.name, f"{secs:.0f} s in {took:.1f} s; turns {len(hyp)};", {k: round(v, 1) for k, v in sorted(who.items())}, flush=True)
    if o.device == "cuda":
        print(f"video memory at most {torch.cuda.max_memory_reserved() / 2**30:.2f} GB")
    return 0


if __name__ == "__main__":
    sys.exit(main())
