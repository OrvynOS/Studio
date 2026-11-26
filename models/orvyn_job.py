"""
The Orvyn Studio model job, for model adapters (one small script per model, run by the GPU worker).

Studio runs an adapter as configured in STUDIO_MODELS_FILE, e.g.
    { "yume": { "renderer": "world-video", "command": ["python", "/models/yume/run.py", "{job}", "{out}"] } }
in the render's directory, sandboxed, with no network. The directory holds:
    job.json       {"renderer", "job": {model, prompt, image, actions, segments, width, height, fps, seed, options}, "limits"}
    actions.json   world-video: [{"keys": "w+right", "seconds": 1.5, "caption": null}, ...]
    segments.json  long-video: [{"prompt": "...", "seconds": 10}, ...]
    <input files>  e.g. the start image named in job.image
The adapter writes its outputs into `out/`:
    world-3d     a .ply (Gaussian splats or points) or a .glb, plus optional previews (.png/.mp4)
    world-video  one .mp4 (h264 plays everywhere)
    long-video   one .mp4
Exit non-zero with a message on stderr if it fails. Studio checks every output (a real PLY with
vertices, a playable video that isn't blank) and the tier's limits (ORVYN_MAX_WIDTH,
ORVYN_MAX_HEIGHT, ORVYN_MAX_SECONDS in the environment).

Usage in an adapter:
    from orvyn_job import Job
    job = Job.load()                     # reads job.json from argv[1]; out dir from argv[2]
    frames = job.key_frames(fps=24)      # world-video: one set of keys per frame
    job.out("world.mp4")                 # a path inside out/
"""

from __future__ import annotations

import json
import os
import sys
from dataclasses import dataclass, field
from pathlib import Path


MOVE = {"w", "a", "s", "d"}
LOOK = {"up", "down", "left", "right"}


@dataclass
class Job:
    renderer: str
    model: str
    prompt: str | None
    image: Path | None
    actions: list[dict]
    segments: list[dict]
    width: int
    height: int
    fps: int
    seed: int
    options: dict
    out_dir: Path
    limits: dict = field(default_factory=dict)

    @staticmethod
    def load(argv: list[str] | None = None) -> "Job":
        argv = argv if argv is not None else sys.argv
        job_path = Path(argv[1] if len(argv) > 1 else "job.json")
        out_dir = Path(argv[2] if len(argv) > 2 else "out")
        raw = json.loads(job_path.read_text())
        j = raw["job"]
        limits = raw.get("limits", {})
        max_w = int(os.environ.get("ORVYN_MAX_WIDTH", limits.get("maxWidth", 1280)))
        max_h = int(os.environ.get("ORVYN_MAX_HEIGHT", limits.get("maxHeight", 720)))
        out_dir.mkdir(parents=True, exist_ok=True)
        image = Path(job_path.parent, j["image"]) if j.get("image") else None
        return Job(
            renderer=raw["renderer"],
            model=j["model"],
            prompt=j.get("prompt"),
            image=image,
            actions=j.get("actions") or [],
            segments=j.get("segments") or [],
            width=min(int(j.get("width") or max_w), max_w),
            height=min(int(j.get("height") or max_h), max_h),
            fps=int(j.get("fps") or 24),
            seed=int(j.get("seed") or 0),
            options=j.get("options") or {},
            out_dir=out_dir,
            limits=limits,
        )

    @property
    def seconds(self) -> float:
        return sum(float(a["seconds"]) for a in self.actions) + sum(float(s["seconds"]) for s in self.segments)

    def out(self, name: str) -> Path:
        return self.out_dir / name

    def key_frames(self, fps: int | None = None) -> list[set[str]]:
        """world-video: the keys held on each frame at `fps` ("none" → empty)."""
        fps = fps or self.fps
        frames: list[set[str]] = []
        for a in self.actions:
            keys = {k.strip() for k in a["keys"].split("+")} - {"none"}
            frames += [keys] * max(1, round(float(a["seconds"]) * fps))
        return frames

    def runs(self, fps: int | None = None) -> list[tuple[str, int]]:
        """world-video: the path as (keys, frames) runs, e.g. [("w", 48), ("w+right", 36)]."""
        fps = fps or self.fps
        return [(a["keys"], max(1, round(float(a["seconds"]) * fps))) for a in self.actions]

    def captions(self) -> list[str]:
        """One caption per step (the prompt when a step has none)."""
        return [a.get("caption") or self.prompt or "" for a in self.actions]

    def timeline(self) -> list[tuple[float, float, str]]:
        """long-video: (start, end, prompt) in seconds."""
        t, out = 0.0, []
        for s in self.segments:
            out.append((t, t + float(s["seconds"]), s["prompt"]))
            t += float(s["seconds"])
        return out


def fail(message: str) -> None:
    print(message, file=sys.stderr)
    sys.exit(1)
