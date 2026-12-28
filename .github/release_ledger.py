"""Join one Linux release build's Cargo messages to metadata and Cargo.lock."""

import json
import sys
import tomllib
from collections import defaultdict
from pathlib import Path


def key(package):
    return package["name"], package["version"], package.get("source")


metadata = json.loads(Path(sys.argv[1]).read_bytes())
packages = {p["id"]: p for p in metadata["packages"]}
locked = defaultdict(list)
for entry in tomllib.loads(Path("Cargo.lock").read_text())["package"]:
    locked[key(entry)].append(entry)

features = defaultdict(set)
libraries = defaultdict(set)
binary = False
finished = False
for line in sys.stdin:
    message = json.loads(line)
    if message["reason"] == "compiler-artifact":
        features[message["package_id"]].update(message["features"])
        target = message["target"]
        if target["kind"] == ["bin"] and target["name"] == "kaji" and message["executable"]:
            binary = True
    elif message["reason"] == "build-script-executed":
        libraries[message["package_id"]].update(message["linked_libs"])
    elif message["reason"] == "build-finished":
        finished = message["success"]

if not binary or not finished or libraries.keys() - features.keys():
    sys.exit("incomplete Kaji build evidence")

rows = []
for package_id in features:
    if package_id not in packages:
        sys.exit("build package missing from Cargo metadata")
    package = packages[package_id]
    name, version, source = key(package)
    matched = locked[key(package)]
    if len(matched) != 1:
        sys.exit(f"missing or ambiguous lock entry for {name} {version}")
    checksum = matched[0].get("checksum")
    license_text = package["license"] or package["license_file"]
    if source is None:
        if package_id not in metadata["workspace_members"] or package["publish"] != []:
            sys.exit(f"expected a private workspace package for {name}")
    elif not checksum or not license_text:
        sys.exit(f"missing checksum or license declaration for {name} {version}")
    rows.append((
        name, version, source, checksum, license_text,
        sorted(features[package_id]), sorted(libraries[package_id]),
    ))

print(f"{len(rows)} packages: name, version, source, checksum, license, features, linked_libs")
for row in sorted(rows):
    print(json.dumps(row))
