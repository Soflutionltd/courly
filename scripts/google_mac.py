"""Register the Apple Google OAuth redirect in either macOS bundle before signing."""
from pathlib import Path
import plistlib
import re
import sys


def client_id():
    value = (Path(__file__).resolve().parents[1] / "assets/macos/google-client-id.txt").read_text().strip()
    if not re.fullmatch(r"235671821887-[a-z0-9]{32}\.apps\.googleusercontent\.com", value):
        raise ValueError("Invalid Courly Apple OAuth client")
    return value


def configure(bundle):
    info = bundle / "Contents/Info.plist"
    config = plistlib.loads(info.read_bytes())
    if config["CFBundleIdentifier"] != "com.soflution.mail":
        raise ValueError("Incorrect bundle for Google sign-in")
    client = client_id()
    if client.encode() not in (bundle / "Contents/MacOS/courly").read_bytes():
        raise ValueError("Native Google OAuth client missing in executable")
    name = "com.soflution.mail.google"
    routes = [route for route in config.get("CFBundleURLTypes", []) if route.get("CFBundleURLName") != name]
    routes.append({
        "CFBundleURLName": name,
        "CFBundleTypeRole": "Editor",
        "CFBundleURLSchemes": [".".join(reversed(client.split(".")))],
    })
    config["CFBundleURLTypes"] = routes
    info.write_bytes(plistlib.dumps(config, sort_keys=False))


if __name__ == "__main__":
    configure(Path(sys.argv[1]))
