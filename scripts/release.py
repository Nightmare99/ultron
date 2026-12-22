"""Stamp the workspace and its two local lockfile entries before a release build."""
import argparse
from pathlib import Path
import tomllib


def bump(version, kind):
    parts = list(map(int, version.split(".")))
    index = ("major", "minor", "patch").index(kind)
    parts[index] += 1
    for position in range(index + 1, 3):
        parts[position] = 0
    return ".".join(map(str, parts))


def stamp(kind):
    manifest = Path("Cargo.toml")
    lock = Path("Cargo.lock")
    text = manifest.read_text()
    old = tomllib.loads(text)["workspace"]["package"]["version"]
    new = bump(old, kind)
    key = f'version = "{old}"'
    value = f'version = "{new}"'
    updated = text.replace(f"[workspace.package]\n{key}", f"[workspace.package]\n{value}")
    if tomllib.loads(updated)["workspace"]["package"]["version"] != new:
        raise ValueError("Could not update workspace version")
    packages = lock.read_text()
    for crate in ("ultron", "ultron-core"):
        prefix = f'name = "{crate}"\n'
        if packages.count(prefix + key) != 1:
            raise ValueError(f"Inconsistent lockfile entry for {crate}")
        packages = packages.replace(prefix + key, prefix + value)
    manifest.write_text(updated)
    lock.write_text(packages)
    return new


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("kind", choices=("major", "minor", "patch"))
    print(stamp(parser.parse_args().kind))
