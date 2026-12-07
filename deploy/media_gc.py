#!/usr/bin/env python3
"""Enforce a strict 100 GiB maximum storage cap on Tuwunel local media.

Evicts oldest media files (by mtime) whenever /var/lib/tuwunel/media exceeds
90% of the effective cap (min(100 GiB, disk_total - 2 GiB safety reserve)),
down to 80% of the cap, while preserving small files (< 128 KiB: avatars & icons).
"""
from __future__ import annotations

import logging
import os
from pathlib import Path
import shutil

logging.basicConfig(level=logging.INFO, format="%(asctime)s %(levelname)s media-gc: %(message)s")
LOG = logging.getLogger("media-gc")

MEDIA_DIR = Path(os.environ.get("RAYE_TUWUNEL_MEDIA_DIR", "/var/lib/tuwunel/media"))
HARD_CAP_BYTES = int(os.environ.get("RAYE_MEDIA_MAX_BYTES", str(100 * 1024 * 1024 * 1024)))
DISK_RESERVE_BYTES = int(os.environ.get("RAYE_MEDIA_DISK_RESERVE_BYTES", str(2 * 1024 * 1024 * 1024)))
PROTECT_SMALL_BYTES = int(os.environ.get("RAYE_MEDIA_PROTECT_SMALL_BYTES", str(128 * 1024)))


def run_gc(media_dir: Path = MEDIA_DIR, hard_cap: int = HARD_CAP_BYTES) -> tuple[int, int]:
    if not media_dir.is_dir():
        return 0, 0
    disk = shutil.disk_usage(media_dir)
    # Never exceed 100 GiB AND never exhaust the underlying partition.
    disk_safe_cap = max(256 * 1024 * 1024, disk.total - DISK_RESERVE_BYTES)
    effective_cap = min(hard_cap, disk_safe_cap)
    high_water = int(effective_cap * 0.90)
    low_water = int(effective_cap * 0.80)

    entries = []
    total = 0
    for p in media_dir.rglob("*"):
        if not p.is_file():
            continue
        try:
            st = p.stat()
        except OSError:
            continue
        total += st.st_size
        if st.st_size >= PROTECT_SMALL_BYTES:
            entries.append((st.st_mtime, st.st_size, p))

    if total <= high_water:
        LOG.info("Media usage OK: %.2f MiB / %.2f GiB cap",
                 total / (1024 * 1024), effective_cap / (1024 ** 3))
        return 0, 0

    entries.sort(key=lambda item: item[0])
    removed_files = 0
    removed_bytes = 0
    for _mtime, size, path in entries:
        if total <= low_water:
            break
        try:
            path.unlink()
            total -= size
            removed_files += 1
            removed_bytes += size
        except OSError:
            continue

    LOG.info("Evicted %d old media files (%.2f MiB freed); usage now %.2f MiB / %.2f GiB cap",
             removed_files, removed_bytes / (1024 * 1024),
             total / (1024 * 1024), effective_cap / (1024 ** 3))
    return removed_files, removed_bytes


if __name__ == "__main__":
    run_gc()
