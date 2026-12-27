"""python windows/quickview/tests/smoke.py target/quickview-win/QuickViewCursor.exe

用本地 FFmpeg 合成视频，验证 Windows 查看器、回环协议和自动输入探针。
不访问 SSH、真实桌面、系统剪贴板或已登录会话。
"""
import argparse
import os
from pathlib import Path
import secrets
import socket
import struct
import subprocess
import tempfile
import time


def generate_video():
    args = [
        "ffmpeg", "-v", "error", "-f", "lavfi",
        "-i", "testsrc2=size=1920x1080:rate=60", "-frames:v", "60",
        "-c:v", "libx264", "-preset", "ultrafast", "-tune", "zerolatency",
        "-x264-params", "aud=1:keyint=60", "-f", "h264", "-",
    ]
    delimiter = b"\0\0\0\1\x09"
    stream = subprocess.check_output(args, timeout=30)
    frames = [delimiter + data for data in stream.split(delimiter)[1:]]
    assert len(frames) == 60
    return frames


def test_stream(exe, software):
    frames = generate_video()
    key = secrets.token_hex(16)
    startup = subprocess.STARTUPINFO()
    startup.dwFlags |= subprocess.STARTF_USESHOWWINDOW
    startup.wShowWindow = subprocess.SW_HIDE
    env = dict(os.environ, QUICKVIEW_TOKEN=key)
    for option in ("QUICKDESK_VIEW_PARENT", "QUICKDESK_TAB_OWNER", "QUICKDESK_QUICKVIEW_EMBEDDED"):
        env.pop(option, None)
    with tempfile.TemporaryDirectory(dir=exe.parent) as tmp, socket.socket() as server:
        server.bind(("127.0.0.1", 0))
        server.listen(1)
        server.settimeout(10)
        log = Path(tmp) / "stats.txt"
        bmp = Path(tmp) / "frame.bmp"
        args = [
            str(exe), "127.0.0.1", str(server.getsockname()[1]), "--probe", "--immediate",
            "--stats", str(log), "--snapshot", str(bmp), "--size", "640", "--seconds", "6",
        ]
        if software:
            args.append("--software")
        with subprocess.Popen(args, env=env, startupinfo=startup) as child:
            conn, _ = server.accept()
            with conn, conn.makefile("rb") as reader:
                conn.settimeout(8)
                assert reader.read(32) == key.encode()
                conn.sendall(struct.pack(">II", 1920, 1080))
                start = time.perf_counter() + .2
                for i in range(180):
                    frame = frames[i % len(frames)]
                    time.sleep(max(0, start + i / 60 - time.perf_counter()))
                    conn.sendall(struct.pack(">IIQ", len(frame), i + 1, time.time_ns() // 1000) + frame)
                conn.shutdown(socket.SHUT_WR)
                events = reader.read().splitlines()
            child.wait(timeout=10)
        stats = log.read_text(encoding="utf-8", errors="replace")
        print(stats.splitlines()[-1])
        assert child.returncode == 0
        assert b"m 960 540" in events and b"b 0 1" in events and b"b 0 0" in events
        for keycode in (50, 52, 54, 56):
            assert f"k {keycode} 1".encode() in events and f"k {keycode} 0".encode() in events
        assert bmp.read_bytes()[:2] == b"BM"
        assert "recv=180 " in stats and "gaps=0 " in stats
        print("QuickView loopback PASS")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("--software", action="store_true")
    options = parser.parse_args()
    test_stream(options.exe.resolve(strict=True), options.software)
