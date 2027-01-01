"""Every argument that a plugin of ours takes can be passed to its command.

packages/engine/src/plugin_contracts_*.blood publishes the commands of our plugins, and the engine
refuses an argument that it does not name, even if the plugin declares and handles it.
"""
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[2]
PUBLISHED = re.compile(r'"([a-zA-Z.]+)" => \.Some\(PublishedCommand \{\s*signature:\s*"([^"]*)"')
DECLARED = re.compile(r'name:\s*"([a-zA-Z.]+)"(?:(?!name:).)*?signature:\s*"([^"]*)"', re.S)


def arguments(signature):
    return {re.split("[?:]", word)[0] for word in signature.split()}


def commands(pattern, files):
    found = {}
    for file in files:
        if not file.name.endswith("_tests.blood"):
            for name, signature in pattern.findall(file.read_text(encoding="utf-8")):
                found.setdefault(name, set()).update(arguments(signature))
    return found


class PluginArguments(unittest.TestCase):
    def test_published(self):
        published = commands(PUBLISHED, ROOT.glob("packages/engine/src/plugin_contracts_*.blood"))
        declared = commands(DECLARED, ROOT.glob("plugins/*/src/**/*.blood"))
        both = published.keys() & declared.keys()
        self.assertGreater(len(both), 150, "the pattern no longer finds the commands")
        hidden = {name: sorted(declared[name] - published[name]) for name in sorted(both) if declared[name] - published[name]}
        self.assertEqual(hidden, {}, "declared by the plugin, but missing in plugin_contracts")


if __name__ == "__main__":
    unittest.main()
