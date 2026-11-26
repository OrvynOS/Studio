# GPU models for Orvyn Studio

The GPU worker can run open world and video models as three renderers:

| Renderer | What it makes | Models |
|---|---|---|
| `world-3d` | an image (or text) → an explorable 3D scene (`.ply` Gaussian splats or `.glb` mesh) | `lyra` (Lyra 1.0, NVIDIA), `hunyuanworld` (HunyuanWorld 1.0, Tencent) |
| `world-video` | an image + a path of keys → a video walking through that world | `yume` (YUME 1.5), `worldplay` (HY-World 1.5, Tencent), `gamecraft` (Hunyuan-GameCraft, Tencent) |
| `long-video` | a timeline of prompts → one long video | `helios` (Helios), `longlive` (LongLive, NVIDIA) |

## Install a model

1. On the GPU server, put the model's repo at a pinned commit, plus its weights, under
   `/models/<id>/`. Create its environment there (`python -m venv /models/<id>/venv`, then install the
   repo's requirements).
2. Write `/models/<id>/run.py`, a small adapter.
   - **Read the job:** `from orvyn_job import Job; job = Job.load()`.
   - **Translate the job into the repo's own inference call:**
     - start image: `job.image`;
     - prompt: `job.prompt`;
     - the path: `job.runs(fps)` or `job.key_frames(fps)`, in the model's action format;
     - the timeline: `job.timeline()`;
     - output size: `job.width` and `job.height`, already clamped to the tier.
   - **Write the result** to `job.out("world.mp4")` (or `scene.ply`).
   - **On failure,** exit non-zero with the reason on stderr.
3. Add the model to `/models/models.json` (start from `models.example.json`). The command is the
   operator's; jobs only supply data, filled in as separate arguments, never through a shell.
4. Check it with a render to `POST /renders`. Studio checks every output: a PLY with vertices and
   intact data, an MP4 that opens, has the right length and isn't blank.

Inside the sandbox:
- the model sees the whole filesystem read-only (so `/models` and its weights), the GPU devices,
  and its render's directory, which is the only place it can write;
- it has no network, so weights must be on disk;
- `HF_HUB_OFFLINE=1` in the adapter avoids network lookups.

To try a worker without a GPU model, `studio-mock-model {job} {out} [ffmpeg]` stands in for one.
It writes a real `.ply` or `.mp4` (the Studio tests use it).

## Licences

Orvyn refuses a model where its licence doesn't apply (`crates/core/src/studio.rs`), using
the client's country from the request.

| Model | Licence | Notes |
|---|---|---|
| Lyra 1.0 | code Apache-2.0; weights NVIDIA Open Model License | Check the weights licence for your use. Lyra **2.0** weights are research-only: not listed. |
| YUME 1.5, Helios, LongLive | Apache-2.0 (LongLive builds on Wan, Apache-2.0) | |
| HunyuanWorld 1.0, HY-WorldPlay, Hunyuan-GameCraft | Tencent Hunyuan Community License | See below. |

The Tencent licence sets these terms:
- **Territory:** it doesn't apply in the EU, the UK or South Korea. Orvyn refuses these models for
  clients there, or whose country is unknown. Host the GPU worker outside those regions too.
- **User cap:** a product with over 1M monthly active users (100M for GameCraft) needs a licence
  from Tencent.
- **Outputs:** they can't be used to train other AI models.
- **Distribution:** ship the licence and a Notice file with it.
- **Disclosure:** a service built on the models must say who provides it and that Tencent isn't
  affiliated. Every output carries that notice, and agents include it in their deliveries.
- **Acceptable use:** Tencent's acceptable use policy applies. It forbids, among other things,
  unlabelled machine-generated public content, so outputs are labelled AI-generated.

LingBot-World 2.0 (non-commercial, CC BY-NC-SA) isn't used.
