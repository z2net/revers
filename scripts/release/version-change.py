"""Detect an eligible version transition on the exact tested main push."""

import json
import os
import re
import subprocess
import tomllib
from pathlib import Path


SEMVER = re.compile(
    r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)"
    r"(?:-(?P<prerelease>[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?"
    r"(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?\Z"
)


def workspace_version(revision):
    manifest = subprocess.check_output(["git", "show", f"{revision}:Cargo.toml"]).decode("utf-8")
    version = tomllib.loads(manifest)["workspace"]["package"]["version"]
    parsed = SEMVER.fullmatch(version) if isinstance(version, str) else None
    if not parsed:
        raise ValueError("Invalid workspace SemVer.")
    prerelease = parsed.group("prerelease")
    if prerelease and any(part.isdecimal() and len(part) > 1 and part.startswith("0") for part in prerelease.split(".")):
        raise ValueError("Invalid numeric SemVer prerelease component.")
    return version, bool(prerelease)


def transition(event):
    if os.environ["GITHUB_EVENT_NAME"] != "push" or event["ref"] != "refs/heads/main":
        raise ValueError("Version detection requires a main push.")
    after = event["after"]
    before = event["before"]
    if event["deleted"] or before == "0" * 40:
        return None
    if event["forced"] or any(not re.fullmatch(r"[0-9a-f]{40}", oid) for oid in (before, after)):
        raise ValueError("Release detection requires an ordinary push with two exact revisions.")
    checkout = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
    if after != checkout or after != os.environ["GITHUB_SHA"] or after != os.environ["TESTED_SHA"]:
        raise ValueError("The checkout, push and tested revisions differ.")
    subprocess.run(["git", "merge-base", "--is-ancestor", before, after], check=True)
    previous, _ = workspace_version(before)
    current, prerelease = workspace_version(after)
    if previous == current:
        return None
    return current, prerelease


with Path(os.environ["GITHUB_EVENT_PATH"]).open(encoding="utf-8") as source:
    change = transition(json.load(source))
with Path(os.environ["GITHUB_OUTPUT"]).open("a", encoding="utf-8") as output:
    if change:
        version, prerelease = change
        output.write(f"version={version}\nprerelease={str(prerelease).lower()}\n")
    else:
        print("No workspace version transition to publish.")
