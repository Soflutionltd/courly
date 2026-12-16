#!/usr/bin/env python3
"""Build a signed, data-only extension channel on the signing Mac."""
import argparse
import base64
import hashlib
import json
from pathlib import Path
import re
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
KEY = Path.home() / ".tauri/courly_updater.key"
BRANCH = "courly-extensions"
REPOSITORY = "https://github.com/Soflutionltd/courly.git"


def run(*args, cwd=ROOT, stdin=None):
    return subprocess.run(args, cwd=cwd, input=stdin, check=True,
                          stdout=subprocess.PIPE).stdout


POLLS = {"org.soflution.templates": 15}
POLL_QUERY = 'query($number:Int!){repository(owner:"Soflutionltd", name:"courly"){discussion(number:$number){number url poll{question totalVoteCount options(first:6){nodes{option totalVoteCount}}}}}}'


def poll_snapshot(number):
    response = json.loads(run("gh", "api", "graphql", "-f", "query=" + POLL_QUERY,
                              "-F", f"number={number}"))
    if response.get("errors"):
        raise ValueError("GitHub returned an incomplete poll")
    discussion = response["data"]["repository"]["discussion"]
    poll = discussion["poll"]
    options = poll["options"]["nodes"]
    labels = ["1 star", "2 stars", "3 stars", "4 stars", "5 stars"]
    if (discussion["number"] != number
            or discussion["url"] != f"https://github.com/Soflutionltd/courly/discussions/{number}"
            or [option["option"] for option in options] != labels):
        raise ValueError("Unexpected GitHub rating poll")
    votes = [option["totalVoteCount"] for option in options]
    if (any(type(count) is not int or not 0 <= count < 2**32 for count in votes)
            or type(poll["totalVoteCount"]) is not int or sum(votes) != poll["totalVoteCount"]):
        raise ValueError("Invalid GitHub poll counts")
    return dict(discussion=number, votes=votes)


def compact(data):
    return json.dumps(data, ensure_ascii=False, sort_keys=True, separators=(",", ":"))


def validate_version(version):
    if (not isinstance(version, str)
            or not re.fullmatch(r"(?:0|[1-9][0-9]{0,19})(?:\.(?:0|[1-9][0-9]{0,19})){2}", version)
            or any(int(part) >= 2**64 for part in version.split("."))):
        raise ValueError("Invalid version")


def sign(payload):
    version = payload["version"]
    validate_version(version)
    content = compact(payload)
    with tempfile.TemporaryDirectory(dir=ROOT / "target") as tmp:
        path = Path(tmp) / "document.json"
        path.write_text(content)
        run("npx", "--offline", "--yes", "@tauri-apps/cli@2.12.4",
            "signer", "sign", "--private-key-path", KEY, "--password", "",
            "--app-version", version, path)
        signature = Path(str(path) + ".sig").read_text().strip()
        sig = Path(tmp) / "signature"
        sig.write_bytes(base64.b64decode(signature, validate=True))
        public = Path(tmp) / "public"
        key = re.search(r'const PUBLIC_KEY: &str = "([^"]+)"',
                        (ROOT / "crates/app/src/updater.rs").read_text())[1]
        public.write_bytes(base64.b64decode(key, validate=True))
        run("minisign", "-Vm", path, "-p", public, "-x", sig)
        fields = sig.read_text().splitlines()[2].removeprefix("trusted comment: ").split("\t")
        if "version:" + version not in fields:
            raise ValueError("Invalid signed version")
        return compact(dict(version=version, signed=content, signature=signature)).encode()


def validate_manifest(meta):
    fields = {"id", "name", "publisher", "description", "description_fr",
              "version", "license", "host"}
    if (not isinstance(meta, dict)
            or set(meta) != fields | {"api", "surfaces", "permissions", "optional"}
            or any(not isinstance(meta[k], str) for k in fields)
            or not re.fullmatch("[a-z][a-z0-9.-]{2,95}", meta["id"])
            or type(meta["api"]) is not int or meta["api"] != 1
            or not 1 <= len(meta["name"].encode()) <= 128 or not meta["publisher"]):
        raise ValueError("Invalid extension manifest")
    validate_version(meta["version"])
    if meta["id"] == "org.soflution.templates":
        if meta["publisher"] != "Soflution":
            raise ValueError("Reserved publisher")
        expected = ("templates", ["panel", "workspace", "compose"],
                    ["templates", "active-draft"], ["assistants"])
    elif meta["id"] == "org.soflution.signatures":
        if meta["publisher"] != "Soflution":
            raise ValueError("Reserved publisher")
        expected = ("signatures", ["workspace"], ["signatures"], [])
    else:
        expected = ("workspace", ["workspace"], [], [])
    if tuple(meta[key] for key in ["host", "surfaces", "permissions", "optional"]) != expected:
        raise ValueError("Unapproved capabilities")


def package(folder):
    meta = json.loads((folder / "manifest.json").read_text())
    validate_manifest(meta)
    examples = []
    for path in sorted((folder / "community").glob("*.json")):
        data = json.loads(path.read_text())
        if type(data.get("format")) is not int or data["format"] != 1 or any(k in data for k in ("account", "id")):
            raise ValueError("Invalid community template")
        if not all(isinstance(data[k], str) for k in ("name", "subject", "html")):
            raise ValueError("Invalid template fields")
        examples.append(data)
    ui = json.loads((folder / "studio.json").read_text())
    component = {"templates": "studio-azur-v1", "signatures": "signatures-azur-v1"}.get(meta["host"], "workspace-v1")
    if ui.get("component") != component or not ui.get("screens"):
        raise ValueError("Invalid native workspace")
    body = dict(kind="courly.package.v1", version=meta["version"], manifest=meta,
                ui=ui, community=examples, license=(folder / "LICENSE").read_text())
    return meta, body


def publish(folder, version):
    # A separate object database keeps application sources and credentials out
    # of the distribution branch. Only the explicit signed files are staged.
    run("git", "init", "-q", "-b", BRANCH, cwd=folder)
    ref = "refs/heads/" + BRANCH
    old = run("git", "ls-remote", REPOSITORY, ref).decode().split()
    if old:
        run("git", "fetch", "--quiet", "--depth=1", REPOSITORY, ref, cwd=folder)
        run("git", "read-tree", "FETCH_HEAD", cwd=folder)
        last = json.loads(run("git", "show", "FETCH_HEAD:catalog.json", cwd=folder))
        before = json.loads(last["signed"])
        newer = lambda a, b: tuple(map(int, a.split("."))) > tuple(map(int, b.split(".")))
        if not newer(version, before["version"]):
            raise ValueError("Bump the catalog version")
        previous = {entry["manifest"]["id"]: entry for entry in before["entries"]}
        current = json.loads(json.loads((folder / "catalog.json").read_text())["signed"])
        for entry in current["entries"]:
            prior = previous.get(entry["manifest"]["id"])
            if prior and entry != prior and not newer(entry["manifest"]["version"], prior["manifest"]["version"]):
                raise ValueError("Bump the extension version")
    run("git", "add", "catalog.json", *sorted((folder / "packages").glob("*.json")), cwd=folder)
    tree = run("git", "write-tree", cwd=folder).decode().strip()
    parents = ["-p", old[0]] if old else []
    commit = run("git", "commit-tree", tree, *parents, "-m",
                 "chore(extensions): publish signed catalog " + version, cwd=folder).decode().strip()
    run("git", "push", REPOSITORY, commit + ":" + ref, cwd=folder)
    if run("git", "ls-remote", REPOSITORY, ref).decode().split()[0] != commit:
        raise RuntimeError("Channel verification failed")
    print(commit)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("version")
    parser.add_argument("output", type=Path)
    parser.add_argument("--publish", action="store_true")
    args = parser.parse_args()
    (ROOT / "target").mkdir(exist_ok=True)
    folder = args.output.resolve()
    folder.mkdir(parents=True, exist_ok=False)
    (folder / "packages").mkdir()
    entries = []
    seen = set()
    for path in sorted((ROOT / "extensions").glob("*/manifest.json")):
        meta, body = package(path.parent)
        if meta["id"] in seen:
            raise ValueError("Duplicate extension id")
        seen.add(meta["id"])
        digest = hashlib.sha256(compact(body).encode()).hexdigest()
        blob = sign(body)
        if len(blob) > 4 * 1024 * 1024:
            raise ValueError("Package too large")
        (folder / "packages" / (digest + ".json")).write_bytes(blob)
        entries.append(dict(manifest=meta, sha256=digest))
    ratings = {key: poll_snapshot(POLLS[key]) for key in sorted(seen.intersection(POLLS))}
    catalog = sign(dict(kind="courly.catalog.v1", version=args.version,
                        entries=entries, ratings=ratings))
    if not entries or len(catalog) > 2 * 1024 * 1024:
        raise ValueError("Invalid catalog size")
    (folder / "catalog.json").write_bytes(catalog)
    if args.publish:
        publish(folder, args.version)


if __name__ == "__main__":
    main()
