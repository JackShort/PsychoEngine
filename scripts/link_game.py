"""Statically bind a pure Venom game and its packages to a player in an isolated workspace.

Set PE_LINK_GAME to a JSON manifest when running native.sh or wasm.sh.
Only the builder chooses packages. A runtime project cannot select local paths.
"""
import argparse
import contextlib
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import tempfile


def checked(value, pattern, key):
    if not isinstance(value, str) or not re.fullmatch(pattern, value):
        raise ValueError(f"Invalid {key} in linked game manifest")
    return value


class Link:
    def __init__(self, path):
        path = Path(path).resolve(strict=True)
        config = json.loads(path.read_text(encoding="utf-8"))
        self.game = checked(config["game"], r"[a-zA-Z0-9_.-]+", "game")
        self.rules = checked(config["rules"], r"[a-zA-Z0-9_.-]+", "rules")
        self.package = checked(config["package"], r"[a-zA-Z0-9_-]+", "package")
        self.namespace = checked(config["namespace"], r"[a-zA-Z_][a-zA-Z_0-9]*", "namespace")
        self.menu = self.menu_namespace = None
        if "menu" in config:
            m = config["menu"]
            if not isinstance(m, dict):
                raise ValueError("Linked menu needs a package and namespace")
            self.menu = checked(m.get("package"), r"[a-zA-Z0-9_-]+", "menu package")
            self.menu_namespace = checked(m.get("namespace"), r"[a-zA-Z_][a-zA-Z_0-9]*", "menu namespace")
        self.files = {}
        entries = config["packages"]
        if not isinstance(entries, dict) or self.package not in entries:
            raise ValueError("Linked game package missing from packages")
        if self.menu and self.menu not in entries:
            raise ValueError("Linked menu package missing from packages")
        for key, rel in entries.items():
            name = checked(key, r"[a-zA-Z0-9_-]+", "package name")
            root = (path.parent / rel).resolve(strict=True)
            manifest = root / "package.blood"
            declaration = manifest.read_text(encoding="utf-8")
            if not re.search(r'Package\s*\{\s*name\s*:\s*"' + re.escape(name) + r'"', declaration):
                raise ValueError(f"{manifest} must declare package {name}")
            if (not re.search(r'\bcaps\s*:\s*\[\s*\]', declaration)
                    or re.search(r'\b(?:ffi|allow_ffi)\s*:', declaration)):
                raise ValueError(f"Linked package {name} must be pure Venom (caps: [], no ffi)")
            sources = sorted((root / "src").rglob("*.blood"))
            if not sources:
                raise ValueError(f"No sources for {name}")
            for source in [manifest, *sources]:
                if source.name.endswith("_tests.blood"):
                    continue
                self.files[f"{name}/{source.relative_to(root).as_posix()}"] = source.read_bytes()
        digest = hashlib.sha256()
        digest.update(json.dumps([self.game, self.rules, self.package, self.namespace]).encode())
        if self.menu:
            digest.update(json.dumps([self.menu, self.menu_namespace]).encode())
        for filename, data in sorted(self.files.items()):
            digest.update(filename.encode() + b"\0" + hashlib.sha256(data).digest())
        self.digest = digest.hexdigest()
        self.directive = f"// @linked {self.package} {self.digest}"
        if self.menu:
            self.directive += f"\n// @menu venom:{self.menu}"

    def script(self):
        ns = self.namespace
        return f"""{self.directive}
pub fn start() -> {ns}.State {{ {ns}.start() }}
pub fn step(mut s: {ns}.State, mut frame: pe.Frame) {{ {ns}.step(mut s, mut frame) }}
pub fn report(s: {ns}.State) -> str {{ {ns}.report(s) }}
"""

    def verify_player(self, path):
        # Verify the complete rules binding, including the optional compiled
        # menu and entry points. export.native and export.web require it too.
        if self.script().strip().encode("utf-8") not in path.read_bytes():
            raise ValueError(f"The player does not contain the requested linked game {self.digest}")

    def install(self, stage):
        packages = stage / "packages"
        for name in {key.split("/")[0] for key in self.files}:
            (packages / name).mkdir(exist_ok=False)
        for filename, data in self.files.items():
            out = packages / filename
            out.parent.mkdir(parents=True, exist_ok=True)
            out.write_bytes(data)
        if self.menu:
            self.install_menu(packages / "pe-menu")
        link = packages / "pe-linked"
        manifest = link / "package.blood"
        old = manifest.read_text(encoding="utf-8")
        needle = "deps: ["
        if old.count(needle) != 1:
            raise ValueError("Unexpected pe-linked dependencies")
        manifest.write_text(old.replace(needle, needle + '\n        Dep { name: "' +
                                       self.package + '", caps: [] }'), encoding="utf-8")
        ns = self.namespace
        (link / "src/source.blood").write_text(f'''/// Generated from the build-time project manifest.
namespace pe_linked

priv const GAME: str = "{self.game}"
priv const RULES: str = "{self.rules}"
priv const DIRECTIVE: str = r#"{self.script().strip()}"#

{self.script()}
priv struct Source {{ root: pe.World<{ns}.State> }}
fn Source.new() -> Source {{ Source {{ root: pe.World.new<{ns}.State>() }} }}
impl pe.Game for Source {{
    fn enter(mut s: Source, move l: pe.Lent) -> i64 {{
        s.root.enter_recorded(move l, start, step, report)
    }}
}}
''', encoding="utf-8")

    def install_menu(self, root):
        manifest = root / "package.blood"
        old = manifest.read_text(encoding="utf-8")
        needle = "deps: ["
        if old.count(needle) != 1:
            raise ValueError("Unexpected pe-menu dependencies")
        manifest.write_text(old.replace(needle, needle + '\n        Dep { name: "' +
                                       self.menu + '", caps: [] }'), encoding="utf-8")
        ns = self.menu_namespace
        (root / "src/linked.blood").write_text(f'''/// Generated from the build-time project manifest.
namespace pe_menu

priv const ENTRY: str = "venom:{self.menu}"

priv fn linked_view(game: std.json.Value, frame: std.json.Value, state: std.json.Value) -> Vec<interface.Piece> {{
    {ns}.view(game, frame, state)
}}

priv fn linked_handle(
    event: std.json.Value, game: std.json.Value, frame: std.json.Value, mut state: std.json.Value,
) -> Vec<std.json.Value> {{
    {ns}.handle(event, game, frame, mut state)
}}
''', encoding="utf-8")


def configured():
    path = os.environ.get("PE_LINK_GAME")
    return Link(path) if path else None


@contextlib.contextmanager
def native_workspace(root, sources):
    link = configured()
    if not link:
        yield root
        return
    with tempfile.TemporaryDirectory(prefix="pe-player-native-stage.") as tmp:
        stage = Path(tmp)
        for rel in sources:
            src = root / rel
            dest = stage / rel
            if src.is_file():
                shutil.copyfile(src, dest)
            elif src.is_dir():
                # Stage Venom sources and native libraries, skipping large
                # Cargo outputs and intermediates outside the package graph.
                shutil.copytree(src, dest, symlinks=True,
                                ignore=shutil.ignore_patterns("target", ".git", ".cache"))
        link.install(stage)
        yield stage


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--script", metavar="LINK_JSON", required=True,
                        help="Print the source binding for scripts/<rules>.venom")
    args = parser.parse_args()
    print(Link(args.script).script(), end="")
