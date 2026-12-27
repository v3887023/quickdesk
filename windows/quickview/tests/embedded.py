"""python -B windows/quickview/tests/embedded.py target/quickview-embed/QuickViewCursor.exe

仅创建屏幕外的测试面板，使用回环视频合成流。所有消息只发送到本测试进程及子进程。
"""
import ctypes as c
from ctypes import wintypes as w
from pathlib import Path
import os
import secrets
import socket
import struct
import subprocess
import sys
import time
import smoke


user = c.windll.user32
user.SetProcessDpiAwarenessContext(c.c_void_p(-4))


def test(exe, host, panel):
    key = secrets.token_hex(16)
    frames = smoke.generate_video()
    env = dict(os.environ, QUICKDESK_QUICKVIEW_EMBEDDED="1", QUICKDESK_VIEW_PARENT=str(panel),
               QUICKDESK_TAB_OWNER=str(host.pid), QUICKVIEW_TOKEN=key)
    with socket.socket() as server:
        server.bind(("127.0.0.1", 0))
        server.listen(1)
        server.settimeout(5)
        args = [str(exe), "127.0.0.1", str(server.getsockname()[1]), "--cursor-feed", "--immediate", "--seconds", "8"]
        invalid = subprocess.run(args, env=dict(env, QUICKDESK_TAB_OWNER="0"), stdout=subprocess.PIPE,
                                 stderr=subprocess.PIPE, timeout=3)
        assert invalid.returncode and not invalid.stdout and b"workspace identity" in invalid.stderr
        with subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=env) as client:
            conn, _ = server.accept()
            with conn, conn.makefile("rb") as reader:
                conn.settimeout(4)
                assert reader.read(32) == key.encode()
                conn.sendall(struct.pack(">II", 1920, 1080))
                for _ in range(50):
                    time.sleep(.05)
                    child = user.GetWindow(panel, 5)
                    if child or client.poll() is not None:
                        break
                assert child
                pid = w.DWORD()
                user.GetWindowThreadProcessId(child, c.byref(pid))
                assert pid.value == client.pid and user.GetParent(child) == panel
                time.sleep(.35)
                assert client.stdout.readline() == b"QUICKVIEW_READY 1920x1080\n"
                client.stdin.write(b"QVC1" + bytes([16, 20, 6, 9]) + b"\xff" * (16 * 20 * 16))
                client.stdin.flush()
                for i, frame in enumerate(frames[:15]):
                    conn.sendall(struct.pack(">IIQ", len(frame), i + 1, time.time_ns() // 1000) + frame)
                    time.sleep(.02)
                time.sleep(.2)

                def post(msg, vk, param=0):
                    assert user.PostMessageW(child, msg, vk, param)
                    time.sleep(.02)

                assert user.SetPropW(panel, "QuickDesk.Keys.1", (1 << 30) | (1 << 28) | 11 | (24 << 21))
                for style in (1, 2, 0, 3):
                    post(0x8473, style)
                for k in (17, 18, 119):
                    post(256, k)
                post(256, 119, 1 << 30)
                for k in (119, 18, 17):
                    post(257, k)
                post(256, 122)
                post(257, 122)
                assert user.GetPropW(panel, "Test.Actions") == 401
                assert user.SetPropW(panel, "QuickDesk.Keys.1", (1 << 30) | 9)
                for k in (120, 122):
                    post(256, k)
                    post(257, k)
                assert user.GetPropW(panel, "Test.Actions") == 40101
                post(256, 17)
                post(256, 86)
                post(257, 86)
                post(8, 0)
                post(257, 17)
                post(16, 0)
                for _ in range(60):
                    time.sleep(.05)
                    if client.poll() is not None:
                        break
                assert client.poll() == 0
                assert not client.stdout.read()
                events = reader.read().splitlines()
                assert [line for line in events if line.startswith(b"k ")] == [
                    b"k 122 1", b"k 122 0", b"k 17 1", b"k 86 1", b"k 86 0"
                ], events
                assert b"r" in events
                print("Embedded READY, shortcuts, input release and close PASS")


if __name__ == "__main__":
    viewer = Path(sys.argv[1]).resolve(strict=True)
    with subprocess.Popen([str(viewer.with_name("PanelHost.exe"))], stdout=subprocess.PIPE) as host:
        root, panel = map(int, host.stdout.readline().split())
        try:
            test(viewer, host, panel)
        finally:
            user.PostMessageW(root, 16, 0, 0)
