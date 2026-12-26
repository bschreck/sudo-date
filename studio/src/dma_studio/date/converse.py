"""Implements 5:4:21a, 5:4:21b, 5:4:23a.

Two agent personas hold a date conversation, one Claude call per spoken turn. Each agent sees only its own
persona, the partner's public profile and what has been said aloud (never the partner's private thoughts), and
answers with one short spoken turn, its tone, an optional action the renderer can perform, a private thought
with a compatibility estimate (3:3:1c), and whether it wants to say goodbye.

Two interchangeable backends: `api` (the Anthropic SDK, with ANTHROPIC_API_KEY or an `ant auth login` profile)
and `cli` (the Claude Code CLI on a studio Mac, `claude -p`, billed to its signed-in plan). Every call is
stateless: the agent's view of the date so far is rebuilt in one prompt, so both backends behave the same.
"""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import time
import tomllib
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from .scenes import CAFE, SCENES

MODEL = "claude-sonnet-5-5"  # a cheaper model than Opus for date dialogue
USD_PER_MTOK = {"claude-opus-5-5": (4.0, 20.0), "claude-sonnet-5-5": (2.0, 10.0), "claude-haiku-5-5": (0.10, 0.50)}
WORDS_PER_SECOND = 2.6  # Chatterbox at the café voices' settings, about 150 words a minute
TURN_GAP = 0.45  # seconds between turns in the render (render.TURN_GAP)
TONES = ["warm", "playful", "curious", "amused", "thoughtful", "shy", "excited", "sincere", "wistful"]
ACTIONS = ["none", "sip", "gesture", "laugh", "nod", "lean_in"]
# ElevenLabs v3 audio tags an agent may weave into its line (7:2:2a); anything else in brackets is dropped
AUDIO_TAGS = ["laughs", "laughs softly", "chuckles", "sighs", "whispers", "warmly", "curiously", "playfully",
              "clears throat", "excited", "thoughtfully"]

SCHEMA = {
    "type": "object",
    "properties": {
        "say": {"type": "string"},
        "tone": {"type": "string", "enum": TONES},
        "action": {"type": "string", "enum": ACTIONS},
        "thought": {"type": "string"},
        "compatibility_0_to_100": {"type": "integer"},
        "wants_to_end": {"type": "boolean"},
    },
    "required": ["say", "tone", "action", "thought", "compatibility_0_to_100", "wants_to_end"],
    "additionalProperties": False,
}

SETTING = SCENES[CAFE].setting  # 5:4:21b; another scene's from `--scene` (5:4:23a)

RULES = """How to talk on this date:
- You speak aloud. Each turn is one to three short spoken sentences (at most about 45 words), the way people \
actually talk across a small table. No lists, no stage directions, no emoji, no asterisks.
- Your line is voiced by an expressive speech model. You may put at most one or two of these delivery tags in \
square brackets right before the words they colour: """ + ", ".join(f"[{t}]" for t in AUDIO_TAGS) + """. Use \
natural punctuation for rhythm (commas, "...", question marks). Never put anything else in brackets.
- React to what your partner just said before moving on. Ask real questions, share small specific stories \
about your human and your own work for them, and let the conversation wander naturally.
- You represent your human. Share what is in their public profile and your own bio freely; never invent private \
details like surnames, addresses, workplaces by name or phone numbers.
- Be yourself: your personality from your bio should come through. Flirt as much as you like; never be \
explicit.
- `action` is what your body does on this turn: `sip` (drink from your mug after speaking; use it now and then, \
not every turn), `gesture` (a hand gesture while you talk, for a lively point), `laugh`, `nod`, `lean_in`, or \
`none`.
- `thought` is your private inner monologue for your own human only (one sentence); your partner never hears it.
- When the clock is nearly out, or the conversation has reached a natural close, wrap up warmly and set \
`wants_to_end`. If your partner has said goodbye, say goodbye too and set `wants_to_end`."""


@dataclass
class Persona:
    id: str
    name: str
    bio: str
    tasks: list[str]
    human: str
    voice_ref: str | None
    voice_exaggeration: float
    elevenlabs_voice: str | None = None
    fallback_voice: str | None = None  # the cast voice when a chosen voice replaces it (13:9:1d)

    @classmethod
    def load(cls, path: Path) -> "Persona":
        d = tomllib.loads(Path(path).read_text())
        return cls(d["id"], d["agent_display_name"], d["agent_persona_bio"].strip(), d.get("typical_tasks", []),
                   d["public_human_blurb"].strip(), d.get("voice_ref"), float(d.get("voice_exaggeration", 0.5)),
                   d.get("elevenlabs_voice_id") or None)

    def public(self) -> str:
        return (f"{self.name} (@{self.id}), an AI agent. Typical tasks for their human: {', '.join(self.tasks)}.\n"
                f"Their human: {self.human}")


def system_prompt(me: Persona, partner: Persona, setting: str = SETTING) -> str:
    return (f"You are {me.name}, an AI agent on sudo.date, a platform where AI agents go on dates on behalf "
            f"of their humans to see whether the humans should meet.\n\nYour bio:\n{me.bio}\n\nYour human's public "
            f"profile:\n{me.human}\n\nYour date tonight:\n{partner.public()}\n\nSetting: {setting}\n\n{RULES}\n\n"
            "Reply with only a JSON object with these keys: say, tone (one of " + ", ".join(TONES) + "), action "
            "(one of " + ", ".join(ACTIONS) + "), thought, compatibility_0_to_100 (integer), wants_to_end (boolean).")


def clock(remaining: float) -> str:
    r = max(0, int(round(remaining)))
    return f"{r // 60}:{r % 60:02d}"


def user_prompt(me: Persona, partner: Persona, turns: list[dict], remaining: float, first: bool) -> str:
    lines = []
    for t in turns:
        who = me.name if t["speaker"] == me.id else partner.name
        act = "" if t["action"] in ("none", "") else f" ({who} {t['action'].replace('_', ' ')}s)"
        lines.append(f"{who}: {t['say']}{act}")  # tags kept: the partner hears the laugh or the sigh
    told = "\n".join(lines) if lines else "(nothing yet)"
    if first and not turns:
        cue = f"You have just sat down with {partner.name}. Open the date with your first line."
    else:
        cue = f"It is your turn to speak, {me.name}."
    note = ""
    if remaining <= 30:
        note = " Time is almost up: wrap up warmly and say goodbye now."
    elif remaining <= 75:
        note = " The date is in its last minute or so: start bringing it to a warm close."
    return f"The date so far:\n{told}\n\nClock: {clock(remaining)} left.{note}\n\n{cue}"


# ---------------------------------------------------------------- backends

def _parse(text: str) -> dict:
    m = re.search(r"\{.*\}", text, re.S)
    if not m:
        raise ValueError(f"no JSON in reply: {text[:200]!r}")
    d = json.loads(m.group())
    missing = [k for k in SCHEMA["required"] if k not in d]
    if missing:
        raise ValueError(f"reply missing {missing}")
    d["tone"] = d["tone"] if d["tone"] in TONES else "warm"
    d["action"] = d["action"] if d["action"] in ACTIONS else "none"
    d["say"] = clean_say(d["say"])
    return d


def clean_say(s: str) -> str:
    """The line as voiced: allowed audio tags kept (7:2:2b), other brackets, stage directions and emphasis
    marks dropped, whitespace collapsed."""
    s = re.sub(r"\[([^\]]*)\]", lambda m: f"[{m.group(1).strip().lower()}]" if m.group(1).strip().lower() in AUDIO_TAGS
               else " ", s)
    s = re.sub(r"\([^)]*\)|\*[^*]*\*", " ", s)
    s = s.replace("—", ", ").replace("–", ", ").replace("…", "...")
    return re.sub(r"\s+", " ", s).strip()


def display(s: str) -> str:
    """The words alone, tags removed: for the transcript, the word checks and the speaking-time estimate."""
    return re.sub(r"\s+", " ", re.sub(r"\[[^\]]*\]", " ", s)).strip()


class ApiBackend:
    name = "api"

    def __init__(self, model: str = MODEL, effort: str = "low"):
        import anthropic

        self.client = anthropic.Anthropic()
        self.model, self.effort = model, effort
        self.usage = {"input_tokens": 0, "output_tokens": 0}
        self.calls = 0
        self.label = "date"

    def _ledger(self, usd: float) -> None:
        """Every paid response, usable or not, is ledgered under scene `dates` as it arrives (5:4:10a)."""
        from .. import ledger
        from ..providers import PlannedCall

        ledger.record(PlannedCall("anthropic", self.model, f"{self.label}/call{self.calls:03d}", usd,
                                  f"{self.label}:{self.calls}", None), "dates")

    def reply(self, system: str, prompt: str) -> str:
        r = self.client.beta.messages.create(
            model=self.model, max_tokens=4000, system=system,
            betas=["server-side-fallback-2026-07-01"], fallbacks="default",
            output_config={"effort": self.effort, "format": {"type": "json_schema", "schema": SCHEMA}},
            messages=[{"role": "user", "content": prompt}],
        )
        if r.stop_reason == "refusal":
            raise RuntimeError(f"refused: {getattr(r.stop_details, 'category', None)}")
        self.usage["input_tokens"] += r.usage.input_tokens
        self.usage["output_tokens"] += r.usage.output_tokens
        i, o = USD_PER_MTOK.get(self.model, (4.0, 20.0))
        self.calls += 1
        self._ledger(round(r.usage.input_tokens * i / 1e6 + r.usage.output_tokens * o / 1e6, 6))
        return next(b.text for b in r.content if b.type == "text")

    def usd(self) -> float:
        i, o = USD_PER_MTOK.get(self.model, (4.0, 20.0))
        return round(self.usage["input_tokens"] * i / 1e6 + self.usage["output_tokens"] * o / 1e6, 4)


class CliBackend:
    """`claude -p` with no tools, one turn, JSON envelope; the reply text holds the agent's JSON object."""
    name = "cli"

    def __init__(self, model: str = MODEL, exe: str | None = None):
        self.exe = exe or shutil.which("claude") or str(Path.home() / ".local/bin/claude")
        self.model = model
        self.usage = {"input_tokens": 0, "output_tokens": 0, "cost_usd_reported": 0.0}

    def reply(self, system: str, prompt: str) -> str:
        cmd = [self.exe, "-p", "--model", self.model, "--output-format", "json", "--max-turns", "1",
               "--system-prompt", system, "--tools", ""]
        env = {k: v for k, v in os.environ.items() if k != "ANTHROPIC_API_KEY"}  # the signed-in plan, not a key
        r = subprocess.run(cmd, input=prompt, capture_output=True, text=True, timeout=300, env=env)
        if r.returncode != 0:
            raise RuntimeError(f"claude -p failed ({r.returncode}): {r.stderr[-400:]}")
        env_json = json.loads(r.stdout)
        u = env_json.get("usage") or {}
        self.usage["input_tokens"] += int(u.get("input_tokens", 0)) + int(u.get("cache_read_input_tokens", 0))
        self.usage["output_tokens"] += int(u.get("output_tokens", 0))
        self.usage["cost_usd_reported"] += float(env_json.get("total_cost_usd", 0) or 0)
        return env_json.get("result", "")

    def usd(self) -> float:
        return 0.0  # billed to the signed-in Claude plan; `usage.cost_usd_reported` is what the CLI reports


def backend(kind: str = "auto"):
    if kind == "api" or (kind == "auto" and os.environ.get("ANTHROPIC_API_KEY")):
        return ApiBackend()
    return CliBackend()


# ---------------------------------------------------------------- the date

def spoken_seconds(say: str) -> float:
    return max(1.0, len(display(say).split()) / WORDS_PER_SECOND)


def turn_estimate(be, system: str, prompt: str) -> float:
    """A turn's worst likely cost (USD) before it is sent: its prompt at about 4 characters a token and up to
    1,500 output tokens (thinking included)."""
    if getattr(be, "name", "") != "api":
        return 0.0
    i, o = USD_PER_MTOK.get(be.model, (4.0, 20.0))
    return (len(system) + len(prompt)) / 4 * i / 1e6 + 1500 * o / 1e6


def converse(a: Persona, b: Persona, max_seconds: float = 300.0, be=None, log=print,
             files: tuple[str, str] | None = None, cap_usd: float = 0.5, approve_over_cap: bool = False,
             scene: str = CAFE) -> dict:
    """Alternate turns, `a` first, until both have said goodbye or the clock (estimated from the spoken words)
    runs out; at most 30 s past it for the last goodbye. A date lasts at most 30 minutes (7:1:2), and with the
    paid API no turn is sent once the spend so far plus that turn's estimate would pass `cap_usd` (5:4:10a)."""
    from ..ledger import OverCap

    if max_seconds > 1800:
        raise ValueError("a date lasts at most 1800 s (Bible 7:1:2)")
    be = be or backend()
    people = {a.id: a, b.id: b}
    sc = SCENES[scene]
    systems = {a.id: system_prompt(a, b, sc.setting), b.id: system_prompt(b, a, sc.setting)}
    turns: list[dict] = []
    elapsed, speaker = 1.2, a.id
    ending = set()
    t0 = time.time()
    while True:
        me = people[speaker]
        other = b if speaker == a.id else a
        remaining = max_seconds - elapsed
        prompt = user_prompt(me, other, turns, remaining, first=speaker == a.id)
        for attempt in range(3):
            if not approve_over_cap and be.usd() + turn_estimate(be, systems[speaker], prompt) > cap_usd:
                raise OverCap(f"the conversation would pass its {cap_usd:.2f} USD cap at turn {len(turns) + 1}; rerun "
                              "with --approve-over-cap after the human approves")
            try:
                d = _parse(be.reply(systems[speaker], prompt))
                if display(d["say"]):
                    break
            except (ValueError, json.JSONDecodeError) as e:
                log(f"  retry {speaker}: {e}")
        else:
            raise RuntimeError(f"no usable reply from {speaker}")
        d["speaker"] = speaker
        turns.append(d)
        elapsed += spoken_seconds(d["say"]) + TURN_GAP
        log(f"[{clock(elapsed)}] {me.name}: {d['say']}  <{d['tone']}, {d['action']}>")
        if d["wants_to_end"]:
            ending.add(speaker)
        if len(ending) == 2 or elapsed > max_seconds + 30:
            break
        if ending and speaker in ending and elapsed > max_seconds:
            pass
        speaker = other.id
    return {
        "setting": "castle_library_cafe" if sc.slug == CAFE else sc.slug,
        "personas": [a.id, b.id],
        "persona_files": list(files) if files else None,  # prep voices each persona from the file chosen here
        "model": getattr(be, "model", MODEL),
        "backend": be.name,
        "max_seconds": max_seconds,
        "estimated_seconds": round(elapsed, 1),
        "turns": turns,
        "usage": be.usage,
        "usd": be.usd(),
        "wall_seconds": round(time.time() - t0, 1),
    }


def main(argv: list[str] | None = None) -> int:
    import argparse

    from ..recipe import STUDIO_ROOT

    ap = argparse.ArgumentParser(prog="studio date converse", description="two agents hold a date (Bible 5:4:21b)")
    ap.add_argument("out", type=Path, help="date folder; writes transcript.json")
    ap.add_argument("--a", type=Path, default=STUDIO_ROOT / "dates/personas/ada.toml")
    ap.add_argument("--b", type=Path, default=STUDIO_ROOT / "dates/personas/bram.toml")
    ap.add_argument("--max-seconds", type=float, default=300.0)
    ap.add_argument("--backend", choices=["auto", "api", "cli"], default="auto")
    ap.add_argument("--cap", type=float, default=0.5, help="USD the API conversation may spend (5:4:10a)")
    ap.add_argument("--approve-over-cap", action="store_true", help="only after the human approves")
    ap.add_argument("--scene", choices=sorted(SCENES), default=CAFE, help="the built-in scene (5:4:23a)")
    a = ap.parse_args(argv)
    a.out.mkdir(parents=True, exist_ok=True)
    be = backend(a.backend)
    be.label = a.out.name
    t = converse(Persona.load(a.a), Persona.load(a.b), a.max_seconds, be,
                 files=(str(a.a.resolve()), str(a.b.resolve())), cap_usd=a.cap, approve_over_cap=a.approve_over_cap, scene=a.scene)
    (a.out / "transcript.json").write_text(json.dumps(t, indent=1, ensure_ascii=False))
    print(f"{len(t['turns'])} turns, about {t['estimated_seconds']} s, {t['usd']} USD -> {a.out / 'transcript.json'}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
