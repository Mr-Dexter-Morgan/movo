"""The full Parakeet on the video card (python with torch + transformers). Model: "model" (folder of the Transformers weights). Same cuts as
the processor's; no limit of 400 s: this program makes the places as it goes. 2 GB of video memory always stay free: a piece that
needs more ends the run with an error, not the computer."""
from pathlib import Path

from . import cuts

OPTIONS = [cuts.option(["lines", "10", "20", "30", "60", "120", "240", "390", "720"])]


def words(model: dict, options: dict, folder: Path, streams: dict):
    import torch
    from transformers import AutoModelForTDT, AutoProcessor
    from transformers.utils import logging

    logging.disable_progress_bar()
    free, total = torch.cuda.mem_get_info()
    torch.cuda.set_per_process_memory_fraction(max(free - 2 * 2**30, 0) / total)
    proc = AutoProcessor.from_pretrained(model["model"])
    net = AutoModelForTDT.from_pretrained(model["model"], dtype=torch.float16).to("cuda").eval()

    def hear(x, a: float, b: float) -> list[list]:
        piece = x[max(int(a * cuts.R), 0):int(b * cuts.R)]
        if len(piece) < cuts.R // 10:
            return []
        given = proc(audio=[piece], sampling_rate=cuts.R, return_tensors="pt").to("cuda")
        given = {k: v.to(net.dtype) if torch.is_floating_point(v) else v for k, v in given.items()}
        with torch.inference_mode():
            out = net.generate(**given, max_new_tokens=int(len(piece) / cuts.R * 40) + 50, return_dict_in_generate=True)
        said: list[list] = []
        for t in proc.decode(out.sequences, durations=out.durations, skip_special_tokens=True)[1][0]:
            if t["token"][:1] == " " or not said:
                said.append([a + t["start"], t["token"].strip()])
            else:
                said[-1][1] += t["token"]
        return said

    for n, x in streams.items():
        yield n, [w for p in cuts.of(options["cut"], x, n, folder) for w in hear(x, *p)]
    print(f"video memory at most {torch.cuda.max_memory_allocated() / 2**20:.0f} MB")
