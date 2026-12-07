#!/usr/bin/env python3
"""Compress uploaded Matrix images and videos transparently before forwarding to Tuwunel.

Listens on RAYE_MEDIA_PROXY_BIND (default 192.168.8.201:8009), intercepts
POST /_matrix/media/{v3,r0}/upload, compresses:
  - Images (JPEG/PNG/WebP/BMP/TIFF) -> WebP quality 84, max 2048px, EXIF stripped
  - Videos (MP4/WebM/MOV/MKV/AVI)   -> H.264 CRF 24 + AAC 128k + faststart, max 1080p
Only replaces the original payload when the compressed result is strictly smaller,
then forwards to Tuwunel (127.0.0.1:8008) preserving Authorization and query params.
"""
from __future__ import annotations

import http.client
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import io
import logging
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
from urllib.parse import parse_qs, urlencode, urlsplit

try:
    from PIL import Image, ImageOps
except ImportError:
    Image = None
    ImageOps = None

logging.basicConfig(level=logging.INFO, format="%(asctime)s %(levelname)s media-proxy: %(message)s")
LOG = logging.getLogger("media-proxy")

BIND_HOST = os.environ.get("RAYE_MEDIA_PROXY_HOST", "192.168.8.201")
BIND_PORT = int(os.environ.get("RAYE_MEDIA_PROXY_PORT", "8009"))
TUWUNEL_HOST = os.environ.get("RAYE_TUWUNEL_HOST", "127.0.0.1")
TUWUNEL_PORT = int(os.environ.get("RAYE_TUWUNEL_PORT", "8008"))
MAX_UPLOAD_BYTES = int(os.environ.get("RAYE_MEDIA_MAX_UPLOAD_BYTES", str(100 * 1024 * 1024)))
MAX_IMAGE_DIM = int(os.environ.get("RAYE_MEDIA_MAX_IMAGE_DIM", "2048"))
IMAGE_QUALITY = int(os.environ.get("RAYE_MEDIA_IMAGE_QUALITY", "84"))
VIDEO_CRF = os.environ.get("RAYE_MEDIA_VIDEO_CRF", "24")
FFMPEG_BIN = shutil.which("ffmpeg")

IMAGE_TYPES = {
    "image/jpeg",
    "image/jpg",
    "image/png",
    "image/webp",
    "image/bmp",
    "image/tiff",
}
VIDEO_TYPES = {
    "video/mp4",
    "video/webm",
    "video/quicktime",
    "video/x-matroska",
    "video/x-msvideo",
    "video/mpeg",
    "video/3gpp",
}


def compress_image(data: bytes, content_type: str) -> tuple[bytes, str, str | None]:
    """Compress static image to WebP (quality 84, max 2048px, EXIF stripped)."""
    if Image is None or len(data) < 8192:
        return data, content_type, None
    try:
        with Image.open(io.BytesIO(data)) as img:
            if getattr(img, "is_animated", False) and getattr(img, "n_frames", 1) > 1:
                return data, content_type, None
            img = ImageOps.exif_transpose(img)
            if img.mode not in ("RGB", "RGBA"):
                img = img.convert("RGBA" if "A" in img.getbands() else "RGB")
            if max(img.size) > MAX_IMAGE_DIM:
                img.thumbnail((MAX_IMAGE_DIM, MAX_IMAGE_DIM), Image.Resampling.LANCZOS)
            out = io.BytesIO()
            img.save(out, format="WEBP", quality=IMAGE_QUALITY, method=4)
            compressed = out.getvalue()
            if 0 < len(compressed) < len(data):
                LOG.info("Image compressed: %d -> %d bytes (%.0f%% saved)",
                         len(data), len(compressed), 100.0 * (1 - len(compressed) / len(data)))
                return compressed, "image/webp", ".webp"
    except Exception as exc:
        LOG.warning("Image compression skipped (%s): %s", content_type, exc)
    return data, content_type, None


def compress_video(data: bytes, content_type: str) -> tuple[bytes, str, str | None]:
    """Transcode video to H.264/AAC MP4 (max 1080p, CRF 24, faststart)."""
    if not FFMPEG_BIN or len(data) < 65536:
        return data, content_type, None
    with tempfile.TemporaryDirectory(prefix="raye-vid-") as td:
        src = Path(td) / "input"
        dst = Path(td) / "output.mp4"
        src.write_bytes(data)
        cmd = [
            FFMPEG_BIN, "-y", "-hide_banner", "-loglevel", "error",
            "-i", str(src),
            "-map_metadata", "-1",
            "-c:v", "libx264", "-crf", VIDEO_CRF, "-preset", "fast",
            "-pix_fmt", "yuv420p",
            "-vf", "scale='min(1920,iw)':'min(1080,ih)':force_original_aspect_ratio=decrease:force_divisible_by=2",
            "-c:a", "aac", "-b:a", "128k",
            "-movflags", "+faststart",
            str(dst),
        ]
        try:
            res = subprocess.run(cmd, timeout=120, capture_output=True)
            if res.returncode == 0 and dst.is_file():
                compressed = dst.read_bytes()
                if 0 < len(compressed) < len(data):
                    LOG.info("Video compressed: %d -> %d bytes (%.0f%% saved)",
                             len(data), len(compressed), 100.0 * (1 - len(compressed) / len(data)))
                    return compressed, "video/mp4", ".mp4"
        except Exception as exc:
            LOG.warning("Video compression skipped (%s): %s", content_type, exc)
    return data, content_type, None


def rewrite_filename_query(path: str, new_ext: str | None) -> str:
    if not new_ext:
        return path
    split = urlsplit(path)
    qs = parse_qs(split.query, keep_blank_values=True)
    if "filename" in qs and qs["filename"]:
        stem = Path(qs["filename"][0]).stem or "media"
        qs["filename"] = [stem + new_ext]
        return f"{split.path}?{urlencode(qs, doseq=True)}"
    return path


class MediaProxyHandler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, fmt, *args):
        pass

    def _forward(self):
        length = int(self.headers.get("Content-Length", "0") or "0")
        if length > MAX_UPLOAD_BYTES:
            body = b'{"errcode":"M_TOO_LARGE","error":"Media exceeds maximum upload size."}'
            self.send_response(413)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return

        payload = self.rfile.read(length) if length > 0 else b""
        raw_ct = (self.headers.get("Content-Type") or "application/octet-stream").split(";")[0].strip().lower()
        target_path = self.path
        new_ct = self.headers.get("Content-Type") or "application/octet-stream"

        if self.command == "POST" and payload:
            if raw_ct in IMAGE_TYPES:
                payload, new_ct, ext = compress_image(payload, new_ct)
                target_path = rewrite_filename_query(target_path, ext)
            elif raw_ct in VIDEO_TYPES:
                payload, new_ct, ext = compress_video(payload, new_ct)
                target_path = rewrite_filename_query(target_path, ext)

        fwd_headers = {}
        for k, v in self.headers.items():
            kl = k.lower()
            if kl in ("host", "connection", "transfer-encoding", "keep-alive", "content-length", "content-type"):
                continue
            fwd_headers[k] = v
        fwd_headers["Host"] = self.headers.get("Host", f"{TUWUNEL_HOST}:{TUWUNEL_PORT}")
        fwd_headers["Content-Type"] = new_ct
        fwd_headers["Content-Length"] = str(len(payload))

        conn = http.client.HTTPConnection(TUWUNEL_HOST, TUWUNEL_PORT, timeout=150)
        try:
            conn.request(self.command, target_path, body=payload, headers=fwd_headers)
            resp = conn.getresponse()
            resp_body = resp.read()
            self.send_response(resp.status, resp.reason)
            for k, v in resp.getheaders():
                kl = k.lower()
                if kl in ("transfer-encoding", "connection", "content-length"):
                    continue
                self.send_header(k, v)
            self.send_header("Content-Length", str(len(resp_body)))
            self.end_headers()
            if self.command != "HEAD":
                self.wfile.write(resp_body)
        except Exception as exc:
            err = f'{{"errcode":"M_UNKNOWN","error":"Media proxy error: {exc}"}}'.encode()
            self.send_response(502)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(err)))
            self.end_headers()
            self.wfile.write(err)
        finally:
            conn.close()

    def do_POST(self): self._forward()
    def do_PUT(self): self._forward()
    def do_OPTIONS(self): self._forward()


if __name__ == "__main__":
    srv = ThreadingHTTPServer((BIND_HOST, BIND_PORT), MediaProxyHandler)
    LOG.info("Listening on %s:%d -> %s:%d (Pillow=%s, ffmpeg=%s)",
             BIND_HOST, BIND_PORT, TUWUNEL_HOST, TUWUNEL_PORT,
             bool(Image), bool(FFMPEG_BIN))
    srv.serve_forever()
