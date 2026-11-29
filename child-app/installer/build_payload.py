"""Validate a native child payload without adding runtime dependencies."""
from pathlib import Path
import sys
import tomllib


def main(stage: Path, *, linux: bool = False) -> None:
    root = Path(__file__).resolve().parents[2]
    version = tomllib.loads((root / "Cargo.toml").read_text())["workspace"]["package"]["version"]
    names = ["kotoyose-child-app"] if linux else ["kotoyose-child-app.exe", "kotoyose-child-background.exe"]
    for name in names:
        if not (stage / "bin" / name).is_file():
            raise SystemExit(f"Missing native binary: {name}")
    print(f"Native child payload validated: {version}")


if __name__ == "__main__":
    main(Path(sys.argv[1]), linux=sys.argv[2:] == ["--linux"])
