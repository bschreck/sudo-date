"""API keys from GCP Secret Manager, held in memory only.

Implements 5:4:10c. The value is read from the stdout pipe of `gcloud` into this
process and is never printed, logged, written to disk, or put on a command line.
"""

from __future__ import annotations

import os
import subprocess
from functools import cache


class SecretUnavailable(RuntimeError):
    pass


@cache
def secret(name: str, project: str) -> str:
    # 13:6:1b: cloud workers get their keys as environment variables from Secret Manager (DMA_SECRET_FAL_API_KEY ...)
    env = os.environ.get("DMA_SECRET_" + name.upper().replace("-", "_"))
    if env:
        return env.strip()
    cmd = ["gcloud", "secrets", "versions", "access", "latest", f"--secret={name}", f"--project={project}", "--quiet"]
    account = os.environ.get("DMA_GCP_ACCOUNT")
    if account:
        cmd.append(f"--account={account}")
    proc = subprocess.run(cmd, capture_output=True, text=True, stdin=subprocess.DEVNULL)
    if proc.returncode != 0:
        # gcloud's stderr never contains the secret value; keep only its first line.
        first = (proc.stderr.strip().splitlines() or ["unknown error"])[0]
        raise SecretUnavailable(f"cannot read secret {name!r} in project {project!r}: {first}")
    value = proc.stdout.strip()
    if not value:
        raise SecretUnavailable(f"secret {name!r} is empty")
    return value
