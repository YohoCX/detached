#!/usr/bin/env python3
"""Explicit cleanup of old Cargo incremental units and completed plan runs."""

import argparse
import contextlib
import fcntl
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import time

LOCKS = (".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock")
NAME = re.compile(r"[A-Za-z0-9_][A-Za-z0-9_.+-]*")
REPO = Path(__file__).resolve().parent.parent


def age_cutoff(value):
    match = re.fullmatch(r"([1-9][0-9]*)([hd])", value)
    if match is None:
        raise ValueError("Set AGE to a positive number of hours (12h) or days (7d).")
    units = 3600 if match[2] == "h" else 86400
    return time.time() - int(match[1]) * units


def real_dir(path):
    return path.is_dir() and not path.is_symlink() and path.resolve() == path


def profiles(target):
    possible = list(target.iterdir())
    for triple in [p for p in possible if p.name.count("-") >= 2 and real_dir(p)]:
        possible.extend(triple.iterdir())
    return sorted(
        p for p in possible
        if real_dir(p) and any((p / name).is_file() for name in LOCKS)
    )


def stale_tree(path, cutoff):
    device = path.parent.stat().st_dev

    def walk_error(error):
        raise error

    try:
        for root, dirs, files in os.walk(path, onerror=walk_error):
            entries = [Path(root), *(Path(root) / entry for entry in dirs + files)]
            for entry in entries:
                metadata = entry.lstat()
                if (metadata.st_dev != device or metadata.st_mtime > cutoff
                        or not (stat.S_ISDIR(metadata.st_mode) or stat.S_ISREG(metadata.st_mode))):
                    return False
        return real_dir(path)
    except FileNotFoundError:
        return False


def build_candidates(cargo_profiles, cutoff):
    for profile in cargo_profiles:
        incremental = profile / "incremental"
        if real_dir(incremental):
            for unit in incremental.iterdir():
                if NAME.fullmatch(unit.name) and real_dir(unit) and stale_tree(unit, cutoff):
                    yield unit


def git(repo, *args):
    return subprocess.run(["git", "-C", repo, *args], capture_output=True, text=True, check=False)


def closed_before(repo, plans, plan, cutoff):
    if (plans / f"{plan}.md").exists():
        return False
    archive = plans / "completed" / f"{plan}.md"
    if not archive.is_file() or archive.is_symlink():
        return False
    relative = archive.relative_to(repo).as_posix()
    if git(repo, "cat-file", "-e", f"HEAD:{relative}").returncode:
        return False
    if git(repo, "diff", "--quiet", "HEAD", "--", relative).returncode:
        return False
    date = git(repo, "log", "-1", "--format=%ct", "HEAD", "--", relative)
    return date.returncode == 0 and date.stdout.strip().isdigit() and int(date.stdout) < cutoff


def run_candidates(repo, target, cutoff):
    runs = target / "runs"
    plans = repo / "docs" / "plans"
    if not real_dir(runs):
        return
    references = set()
    for folder in [plans, plans / "journal"]:
        if real_dir(folder):
            for doc in folder.glob("*.md"):
                references.update(re.findall(
                    r"target/runs/[A-Za-z0-9_.+-]+(?:/[A-Za-z0-9_.+-]+)*",
                    doc.read_text(errors="replace"),
                ))
    for run in runs.iterdir():
        if not NAME.fullmatch(run.name) or not real_dir(run) or not closed_before(repo, plans, run.name, cutoff):
            continue
        for task in run.iterdir():
            key = "target/" + task.relative_to(target).as_posix()
            protected = any(ref == key or ref.startswith(key + "/")
                            or key.startswith(ref + "/") for ref in references)
            if NAME.fullmatch(task.name) and not protected and real_dir(task) and stale_tree(task, cutoff):
                yield task


@contextlib.contextmanager
def exclusive(path, create=False):
    flags = os.O_RDWR | os.O_NOFOLLOW
    if create:
        flags |= os.O_CREAT
    with os.fdopen(os.open(path, flags, 0o600), "rb+") as handle:
        if not stat.S_ISREG(os.fstat(handle.fileno()).st_mode):
            raise ValueError(f"Lock is not a regular file: {path}")
        fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
        fcntl.lockf(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield


def execute(repo, target, kind, cutoff, dry_run):
    if not target.exists():
        print("Nothing to clean.")
        return
    cargo_profiles = profiles(target) if kind == "build" else []
    candidates = list(build_candidates(cargo_profiles, cutoff) if kind == "build"
                      else run_candidates(repo, target, cutoff))
    if dry_run:
        for path in sorted(candidates):
            print(path.relative_to(target))
        print(f"{len(candidates)} candidate(s) in {target}")
        return
    with exclusive(target / ".detached-cleanup.lock", create=True):
        with tempfile.TemporaryDirectory(prefix=".detached-clean-", dir=target) as trash:
            with contextlib.ExitStack() as locks:
                for profile in cargo_profiles:
                    for name in LOCKS:
                        locks.enter_context(exclusive(profile / name, create=True))
                if kind == "build":
                    if profiles(target) != cargo_profiles:
                        raise BlockingIOError("Cargo profiles changed while acquiring their locks.")
                    checked = set(path for path in candidates if stale_tree(path, cutoff))
                else:
                    checked = set(run_candidates(repo, target, cutoff))
                removed = 0
                for source in sorted(set(candidates) & checked):
                    source.rename(Path(trash) / str(removed))
                    print(source.relative_to(target))
                    removed += 1
            # Delete after releasing Cargo's locks.
    print(f"{removed} removed from {target}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("kind", choices=["build", "runs"])
    args = parser.parse_args()
    try:
        cutoff = age_cutoff(os.environ.get("AGE", ""))
        dry_run = os.environ.get("DRY_RUN", "0")
        if dry_run not in {"0", "1"}:
            raise ValueError("DRY_RUN must be 0 or 1.")
        target = Path(os.environ.get("CARGO_TARGET_DIR") or REPO / "target").resolve()
        execute(REPO, target, args.kind, cutoff, dry_run == "1")
    except BlockingIOError as error:
        print(f"Cleanup is busy: {error}", file=sys.stderr)
        return 3
    except ValueError as error:
        parser.error(str(error))
    except OSError as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
