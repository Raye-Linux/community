#!/usr/bin/env python3
"""Report Tuwunel media storage usage. It never deletes anything.

Deletion belongs to the reference-based lifecycle in raye-community
(src/media.rs): unreferenced media is purged through Tuwunel's admin room once
its retention period ends, and uploads are refused (`storage_full`) when the
attachment store reaches RAYE_MEDIA_STORAGE_CAP_BYTES. Files still referenced by
messages are never evicted to make room.

This timer only logs usage and warns when the volume runs short, so operators
can add capacity before uploads start being refused.
"""
from __future__ import annotations

import logging
import os
from pathlib import Path
import shutil

logging.basicConfig(level=logging.INFO, format="%(asctime)s %(levelname)s media-usage: %(message)s")
LOG = logging.getLogger("media-usage")

MEDIA_DIR = Path(os.environ.get("RAYE_TUWUNEL_MEDIA_DIR", "/var/lib/tuwunel/media"))
WARN_FREE_FRACTION = float(os.environ.get("RAYE_MEDIA_WARN_FREE_FRACTION", "0.10"))


def report(media_dir: Path = MEDIA_DIR) -> tuple[int, int, int]:
    if not media_dir.is_dir():
        LOG.warning("media directory %s not found", media_dir)
        return 0, 0, 0
    used = sum(p.stat().st_size for p in media_dir.rglob("*") if p.is_file())
    disk = shutil.disk_usage(media_dir)
    LOG.info("media %.1f GiB; volume %.1f GiB free of %.1f GiB", used / 2**30, disk.free / 2**30, disk.total / 2**30)
    if disk.free < disk.total * WARN_FREE_FRACTION:
        LOG.warning("volume below %.0f%% free: add capacity or lower RAYE_MEDIA_STORAGE_CAP_BYTES", WARN_FREE_FRACTION * 100)
    return used, disk.free, disk.total


if __name__ == "__main__":
    report()
