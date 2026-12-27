"""Checks «Музика під час диктування» against real programs of our own: one that plays into the virtual cable gets quieter
and gets its volume back, both by a fade whose steps are watched, also after Movo closed or died in the middle of one; a muted player with Windows' media controls is paused and plays
again, one paused before is left alone. Other programs are never touched, whatever they play.

python -X utf8 tools/check_music.py      needs `cargo build --release -p audio --examples`
"""
import json
import math
import os
import struct
import subprocess
import sys
import tempfile
import time
import wave
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PLAY = ROOT / "target" / "release" / "examples" / "play.exe"
CABLE = "CABLE Input"
SECONDS = 90
PLAYER = r"""
$ErrorActionPreference = 'Stop'
$null = [Windows.Media.Playback.MediaPlayer, Windows.Media, ContentType = WindowsRuntime]
$null = [Windows.Media.Core.MediaSource, Windows.Media, ContentType = WindowsRuntime]
$p = [Windows.Media.Playback.MediaPlayer]::new()
$p.IsMuted = $true
$p.IsLoopingEnabled = $true
$p.Source = [Windows.Media.Core.MediaSource]::CreateFromUri([Uri]$env:MUSIC_FILE)
$p.Play()
'plays'
Start-Sleep -Seconds 90
"""


def tone(f: Path):
    with wave.open(str(f), "wb") as w:
        w.setparams((1, 2, 16000, 0, "NONE", ""))
        w.writeframes(b"".join(struct.pack("<h", int(3000 * math.sin(i * 0.17))) for i in range(16000 * SECONDS)))


def tests_of_movo() -> str:
    """The program's unit tests, built as `cargo test --workspace` does, so that build is used again."""
    r = subprocess.run(["cargo", "test", "--release", "--workspace", "--no-run", "--message-format", "json"], cwd=ROOT, stdout=subprocess.PIPE, text=True,
                       encoding="utf-8", check=True)
    built = [json.loads(line) for line in r.stdout.splitlines() if line.startswith("{")]
    return next(b["executable"] for b in built if b.get("executable") and b["target"]["name"] == "movo" and b["profile"]["test"])


def rust(exe: str, name: str, **env: str) -> tuple[bool, str]:
    r = subprocess.run([exe, "--ignored", "--nocapture", name], cwd=ROOT, env={**os.environ, **env}, capture_output=True, text=True,
                       encoding="utf-8", errors="replace", timeout=60)
    out = r.stdout + r.stderr
    return r.returncode == 0 and "1 passed" in out, out


def main():
    failed = False
    exe = tests_of_movo()
    outputs = subprocess.run([str(PLAY.with_name("hear.exe")), "--outputs"], capture_output=True, text=True, encoding="utf-8").stdout
    with tempfile.TemporaryDirectory(prefix="movo-music-") as tmp:
        f = Path(tmp) / "tone.wav"
        tone(f)
        started = []
        try:
            if CABLE in outputs:
                p = subprocess.Popen([str(PLAY), str(f), str(SECONDS)], env={**os.environ, "MOVO_PLAY_TO": CABLE})
                started.append(p)
                time.sleep(1.5)
                ok, out = rust(exe, "a_real_program_fades_and_gets_its_volume_back", MUSIC_PID=str(p.pid))
                print("PASS" if ok else f"FAIL\n{out[-2500:]}\n", "the volume of a real program")
                print("\n".join(f"     {line}" for line in out.splitlines() if line.startswith("to ")))
                failed |= not ok
            else:
                print("SKIP the volume of a real program: no virtual cable")
            p = subprocess.Popen(["powershell", "-NoProfile", "-NonInteractive", "-Command", PLAYER], env={**os.environ, "MUSIC_FILE": f.as_uri()},
                                 stdout=subprocess.PIPE, text=True, creationflags=subprocess.CREATE_NO_WINDOW)
            started.append(p)
            p.stdout.readline()
            time.sleep(2)
            ok, out = rust(exe, "a_real_player_is_paused_and_plays_again", MUSIC_APP="powershell")
            print("PASS" if ok else f"FAIL\n{out[-2500:]}\n", "the pause of a real player")
            failed |= not ok
        finally:
            for p in started:
                p.kill()
                p.wait(10)
    sys.exit(failed)


if __name__ == "__main__":
    main()
