#!/usr/bin/env python3
"""Stage the same native Google OAuth client as the public Mac app."""
import hashlib
import json
import os
from pathlib import Path
import platform
import plistlib
import resource
import socket
import subprocess as sp
import sys
import tempfile

sys.dont_write_bytecode = True
import google_mac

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
    env = dict(os.environ)
    for name in ("COURLY_GOOGLE_CLIENT_ID", "COURLY_GOOGLE_CLIENT_SECRET", "COURLY_GOOGLE_KEYCHAIN_SHA256"):
        env.pop(name, None)
    # Optional recovery of already-issued desktop grants only. An ordinary
    # installation, including the first one on a clean Mac, needs no vault.
    if credentials is not None:
        project = credentials.get("project_id", "").lower()
        client = credentials.get("client_id", "")
        secret = credentials.get("client_secret", "")
        require("courly" in project and "soflution" in project, "Unexpected project")
        verify_client(client, installed)
        require(client != google_mac.client_id(), "Native clients cannot have a secret")
        require(isinstance(secret, str) and 20 <= len(secret) <= 256
                and all(33 <= ord(char) <= 126 for char in secret), "Invalid credential")
        fingerprint = hashlib.sha256(secret.encode()).hexdigest()
        env.update(COURLY_GOOGLE_CLIENT_ID=client, COURLY_GOOGLE_KEYCHAIN_SHA256=fingerprint)
    print("Building Courly with native Google OAuth.", flush=True)
    log = folder / "build.log"
    with log.open("xb") as output:
        sp.run(["cargo", "+1.99.0", "build", "--release", "--offline", "--locked",
                "-p", "runner", "--target", TARGET], env=env, stdout=output, stderr=sp.STDOUT, check=True)
    require(b"warning:" not in log.read_bytes(), "Build warnings, staging stopped")
    executable = Path("target") / TARGET / "release/courly"
    if credentials is not None:
        raw = executable.read_bytes()
        require(fingerprint.encode() in raw and client.encode() in raw, "Keychain configuration missing")
        require(secret.encode() not in raw, "Unexpected credential in compiler output")
    stage = folder / APP.name
    (stage / BINARY).parent.mkdir(parents=True)
    for entry in ("Contents/Info.plist", "Contents/Resources"):
        sp.run(["/usr/bin/ditto", APP / entry, stage / entry], check=True)
    (stage / "Contents/Resources/NOTICE").write_bytes(Path("NOTICE").read_bytes())
    sp.run(["/usr/bin/ditto", executable, stage / BINARY], check=True)
    metadata = json.loads(sp.check_output(
        ["cargo", "+1.99.0", "metadata", "--locked", "--offline", "--no-deps", "--format-version", "1"],
        env=env,
    ))
    version = next(package["version"] for package in metadata["packages"] if package["name"] == "runner")
    info = stage / "Contents/Info.plist"
    config = plistlib.loads(info.read_bytes())
    config["CFBundleShortVersionString"] = config["CFBundleVersion"] = version
    info.write_bytes(plistlib.dumps(config, sort_keys=False))
    google_mac.configure(stage)
    sp.run(["/usr/bin/codesign", "--force", "--options", "runtime", "--timestamp",
            "--entitlements", "assets/macos/Courly.entitlements", "--sign",
            f"Developer ID Application: Soflution ltd ({TEAM})", stage], check=True)
    verify_app(stage)
    signed = (stage / BINARY).read_bytes()
    if credentials is not None:
        require(fingerprint.encode() in signed and client.encode() in signed, "Signed app configuration missing")
        for path in stage.rglob("*"):
            if path.is_file():
                require(secret.encode() not in path.read_bytes(), "Unexpected credential in signed app")
        sp.run([stage / BINARY, "--provision-google-keychain"], input=secret.encode(), timeout=90, check=True)
        sp.run([stage / BINARY, "--verify-google-keychain"], stdin=sp.DEVNULL, timeout=45, check=True)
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
    require(sys.argv[1:] in ([], ["--restore-legacy-client"]), "Unexpected build arguments")
    build(receive() if sys.argv[1:] else None, folder)
