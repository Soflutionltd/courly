#!/usr/bin/env python3
"""Stage a private Apple Silicon app with Google Mail credentials from LocalVault."""
import hashlib
import json
import os
from pathlib import Path
import platform
import resource
import secrets
import socket
import subprocess as sp
import sys
import tempfile

APP = Path("/Applications/Courly.app")
BINARY = Path("Contents/MacOS/courly")
TEAM = "TB8CC687M3"
TARGET = "aarch64-apple-darwin"


def require(condition, reason):
    if not condition:
        raise SystemExit(reason)


def receive():
    with tempfile.TemporaryDirectory(dir=(Path.home() / "Library/Caches").resolve(), prefix="lv-") as directory:
        path = str(Path(directory) / "attachment.sock")
        with socket.socket(socket.AF_UNIX) as server:
            require(len(os.fsencode(path)) < 104, "The project path is too long for a private socket")
            server.settimeout(300)
            server.bind(path)
            server.listen(1)
            print(path, flush=True)
            conn, _ = server.accept()
        with conn:
            conn.settimeout(10)
            # Darwin LOCAL_PEERPID, followed by a check of the signed running process.
            pid = conn.getsockopt(0, 2)
            require(pid > 0, "Invalid local peer")
            requirement = f'anchor apple generic and certificate leaf[subject.OU] = {TEAM} and identifier "vault-mcp"'
            sp.run(["/usr/bin/codesign", "--verify", "-R=" + requirement, str(pid)], check=True)
            conn.sendall(b"LocalVault attachment v1\n")
            with conn.makefile("rb") as stream:
                payload = stream.read(65537)
            require(0 < len(payload) <= 65536, "Missing or oversized OAuth attachment")
            try:
                return json.loads(payload)["installed"]
            except (ValueError, KeyError, TypeError):
                raise SystemExit("Expected a Google desktop client") from None


def verify_app(bundle):
    requirement = f'anchor apple generic and certificate leaf[subject.OU] = {TEAM} and identifier "com.soflution.mail"'
    sp.run(["/usr/bin/codesign", "--verify", "--deep", "--strict", "-R=" + requirement, bundle], check=True)


def verify_client(client, installed):
    require(isinstance(client, str) and client.endswith(".apps.googleusercontent.com"),
            "Invalid Google Mail client")
    reference = installed
    if b".apps.googleusercontent.com" not in installed:
        # A build without OAuth has no public client ID to compare. Require a
        # signed prior installation, never a substitute for a mismatching ID.
        prior = os.environ.get("COURLY_SIGNED_REFERENCE")
        require(prior, "Missing signed Google Mail reference")
        bundle = Path(prior).resolve(strict=True)
        verify_app(bundle)
        reference = (bundle / BINARY).read_bytes()
    require(client.encode() in reference, "Unexpected Google Mail client")


def build(credentials, folder):
    installed = (APP / BINARY).read_bytes()
    project = credentials.get("project_id", "").lower()
    client = credentials.get("client_id", "")
    secret = credentials.get("client_secret", "")
    require("courly" in project and "soflution" in project, "Unexpected project")
    verify_client(client, installed)
    require(isinstance(secret, str) and secret.isascii() and 20 <= len(secret) <= 256, "Invalid credential")
    # Rust records option_env! values in dep-info. Reserve the exact byte length
    # with a unique build token and personalize only the unsigned app before signing.
    token = secrets.token_hex(len(secret))[:len(secret)]
    require(token != secret, "Build token collision")
    env = dict(os.environ, COURLY_GOOGLE_CLIENT_ID=client, COURLY_GOOGLE_CLIENT_SECRET=token)
    print("Validated LocalVault attachment. Building Courly.", flush=True)
    log = folder / "build.log"
    with log.open("xb") as output:
        sp.run(["cargo", "+1.99.0", "build", "--release", "--offline", "--locked",
                "-p", "runner", "--target", TARGET], env=env, stdout=output, stderr=sp.STDOUT, check=True)
    require(b"warning:" not in log.read_bytes(), "Build warnings, staging stopped")
    executable = Path("target") / TARGET / "release/courly"
    raw = executable.read_bytes()
    require(raw.count(token.encode()) >= 1 and client.encode() in raw, "OAuth slot missing")
    require(secret.encode() not in raw, "Unexpected credential in compiler output")
    stage = folder / APP.name
    sp.run(["/usr/bin/ditto", APP, stage], check=True)
    (stage / "Contents/Resources/NOTICE").write_bytes(Path("NOTICE").read_bytes())
    (stage / BINARY).write_bytes(raw.replace(token.encode(), secret.encode()))
    sp.run(["/usr/bin/codesign", "--force", "--options", "runtime", "--timestamp",
            "--entitlements", "assets/macos/Courly.entitlements", "--sign",
            f"Developer ID Application: Soflution ltd ({TEAM})", stage], check=True)
    sp.run(["/usr/bin/codesign", "--verify", "--deep", "--strict", stage], check=True)
    signed = (stage / BINARY).read_bytes()
    require(secret.encode() in signed and token.encode() not in signed and client.encode() in signed,
            "Signed app credential check failed")
    for name, content in [("before", installed), ("new", signed)]:
        (folder / (name + ".sha256")).write_text(hashlib.sha256(content).hexdigest() + "\n")
    print("Signature and Google Mail configuration verified.", flush=True)


if __name__ == "__main__":
    require(sys.platform == "darwin" and platform.machine() == "arm64", "Apple Silicon required")
    os.umask(0o077)
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    os.chdir(Path(__file__).resolve().parents[1])
    sp.run(["git", "diff", "--quiet", "HEAD"], check=True)
    verify_app(APP)
    revision = sp.check_output(["git", "rev-parse", "--short", "HEAD"], text=True).strip()
    folder = Path("target") / ("mac-" + revision)
    folder.mkdir(mode=0o700, exist_ok=True)
    require(not (folder / APP.name).exists() and not (folder / "build.log").exists(), "Stage already exists")
    build(receive(), folder)
