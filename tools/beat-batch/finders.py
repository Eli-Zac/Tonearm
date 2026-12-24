"""Beat finders for Tonearm's beat line batches (docs/automix-plan.md, step 4).

Runs on the developer's computer only, never in the app. For each song id
given, reads the song from Tonearm's audio cache (or a folder of WAV files
with the voice taken out, `probe_without_voice`) and writes what each finder
hears: its beats and bar starts, in seconds. The batch then scores each
finder against the mixes fixed by ear (`fix_check` in tonearm-core).

    python finders.py <cache folder> <ids file> <out.json> [finder ...]

Finders: beat_this (the full Beat This! model, on the GPU when there is
one), madmom (its downbeat network with a bar-tracking DBN).
"""

import json
import sys
import time
from pathlib import Path

import av
import numpy as np

RATE = 44100


def load(path: Path) -> np.ndarray:
    """The song as mono float32 at RATE."""
    with av.open(str(path)) as f:
        stream = f.streams.audio[0]
        out = av.AudioResampler(format="flt", layout="mono", rate=RATE)
        parts = []
        for frame in f.decode(stream):
            for r in out.resample(frame):
                parts.append(r.to_ndarray().reshape(-1))
        for r in out.resample(None):
            parts.append(r.to_ndarray().reshape(-1))
    return np.concatenate(parts).astype(np.float32)


def beat_this_finder():
    import torch
    from beat_this.inference import Audio2Beats

    device = "cuda" if torch.cuda.is_available() else "cpu"
    model = Audio2Beats(checkpoint_path="final0", device=device, dbn=False)

    def find(signal: np.ndarray):
        beats, downbeats = model(signal, RATE)
        return [float(b) for b in beats], [float(d) for d in downbeats]

    return find


def madmom_finder():
    from madmom.audio.signal import Signal
    from madmom.features.downbeats import DBNDownBeatTrackingProcessor, RNNDownBeatProcessor

    rnn = RNNDownBeatProcessor()
    dbn = DBNDownBeatTrackingProcessor(beats_per_bar=[3, 4], fps=100)

    def find(signal: np.ndarray):
        found = dbn(rnn(Signal(signal, sample_rate=RATE, num_channels=1)))
        beats = [float(t) for t, _ in found]
        downbeats = [float(t) for t, n in found if int(n) == 1]
        return beats, downbeats

    return find


FINDERS = {"beat_this": beat_this_finder, "madmom": madmom_finder}


class Progress:
    """progress.json beside the output, read by the Claude Code pane that
    follows batches (`ssh gamingpc type ...`): how far the run is, what it is
    on, each step's count and time, errors, and its last lines."""

    def __init__(self, path: Path, job: str, total: int):
        self.path = path
        self.state = {
            "job": job, "status": "running", "started": time.time(), "updated": time.time(),
            "done": 0, "total": total, "item": "", "step": "", "steps": {}, "errors": [], "log": [],
        }
        self.write()

    def write(self) -> None:
        self.state["updated"] = time.time()
        tmp = self.path.with_suffix(".tmp")
        tmp.write_text(json.dumps(self.state))
        # Windows refuses the swap while the pane is reading the old file:
        # try again shortly, and never let progress stop the batch.
        for _ in range(20):
            try:
                tmp.replace(self.path)
                return
            except PermissionError:
                time.sleep(0.05)

    def say(self, line: str) -> None:
        print(line, flush=True)
        self.state["log"] = (self.state["log"] + [line])[-40:]
        self.write()

    def on(self, item: str, step: str) -> None:
        self.state["item"], self.state["step"] = item, step
        self.write()

    def took(self, step: str, seconds: float) -> None:
        s = self.state["steps"].setdefault(step, {"count": 0, "seconds": 0.0})
        s["count"] += 1
        s["seconds"] += seconds

    def error(self, line: str) -> None:
        self.state["errors"] = (self.state["errors"] + [line])[-20:]
        self.say(f"error: {line}")

    def end(self, status: str) -> None:
        self.state["status"], self.state["item"], self.state["step"] = status, "", ""
        self.write()


def main() -> None:
    cache, ids_file, out_file = Path(sys.argv[1]), Path(sys.argv[2]), Path(sys.argv[3])
    names = sys.argv[4:] or list(FINDERS)
    ids = [line.strip() for line in ids_file.read_text().splitlines() if line.strip()]
    found = json.loads(out_file.read_text()) if out_file.exists() else {}
    progress = Progress(out_file.parent / "progress.json", f"Beat finders: {', '.join(names)}", len(ids))
    try:
        progress.on("", "loading the finders")
        finders = {name: FINDERS[name]() for name in names}
        for n, song in enumerate(ids, 1):
            path = next((p for p in (cache / f"{song}{kind}" for kind in (".m4a", ".wav")) if p.exists()), None)
            if path is None:
                progress.error(f"{song}: not in the cache")
            else:
                try:
                    progress.on(song, "decoding")
                    start = time.time()
                    signal = load(path)
                    progress.took("decoding", time.time() - start)
                    for name, find in finders.items():
                        if name in found.get(song, {}):
                            continue
                        progress.on(song, name)
                        start = time.time()
                        beats, downbeats = find(signal)
                        progress.took(name, time.time() - start)
                        found.setdefault(song, {})[name] = {"beats": beats, "downbeats": downbeats}
                        progress.say(f"{n}/{len(ids)} {song} {name}: {len(beats)} beats, {len(downbeats)} bars, {time.time() - start:.1f} s")
                    out_file.write_text(json.dumps(found))
                except Exception as e:  # one bad song doesn't stop the batch
                    progress.error(f"{song}: {type(e).__name__}: {e}")
            progress.state["done"] = n
            progress.write()
        progress.end("done")
    except BaseException as e:
        progress.error(f"stopped: {type(e).__name__}: {e}")
        progress.end("failed")
        raise


if __name__ == "__main__":
    main()
