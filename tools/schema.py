"""Validate the restricted vocabulary in the repository's JSON Schemas.

Engine validation remains authoritative for capabilities and execution budgets.
The CI runner needs only the Python standard library and a pinned engine.
"""
from pathlib import Path
import json
import re

SCHEMA = Path(__file__).resolve().parents[1] / "schemas"
VOCABULARY = frozenset("""
$ref $schema $defs title description required additionalProperties properties
type maxProperties minProperties propertyNames items maxItems minItems uniqueItems
maxLength minLength pattern enum const minimum maximum
""".split())


def validate(name, data):
    root = json.loads((SCHEMA / (name + ".schema.json")).read_text(encoding="utf-8"))

    def visit(schema, value, path):
        def require(condition, message):
            if not condition:
                raise ValueError(f"{path} {message}")

        unknown = set(schema) - VOCABULARY
        require(not unknown, f"unsupported schema keywords {unknown}")
        if "$ref" in schema:
            ref = schema["$ref"]
            require(ref.startswith("#/$defs/"), "expected a local schema definition")
            visit(root["$defs"][ref[8:]], value, path)
        if "const" in schema:
            require(value == schema["const"] and type(value) is type(schema["const"]), "unexpected constant")
        if "enum" in schema:
            require(any(type(value) is type(v) and value == v for v in schema["enum"]), "unknown enum value")
        if "type" in schema:
            expected = schema["type"]
            require(type(value) is {"object": dict, "string": str, "array": list, "integer": int}[expected],
                    "expected " + expected)
        if isinstance(value, dict):
            missing = set(schema.get("required", [])) - value.keys()
            require(not missing, f"missing fields {missing}")
            require(schema.get("minProperties", 0) <= len(value) <= schema.get("maxProperties", len(value)),
                    "invalid object size")
            for key, child in value.items():
                if "propertyNames" in schema:
                    visit(schema["propertyNames"], key, path + "/" + key)
                child_schema = schema.get("properties", {}).get(key, schema.get("additionalProperties", True))
                require(child_schema is not False, "unknown field " + key)
                if isinstance(child_schema, dict):
                    visit(child_schema, child, path + "/" + key)
        elif isinstance(value, list):
            require(schema.get("minItems", 0) <= len(value) <= schema.get("maxItems", len(value)),
                    "invalid array length")
            if schema.get("uniqueItems"):
                require(len({json.dumps(v, sort_keys=True) for v in value}) == len(value), "duplicate entries")
            if "items" in schema:
                for index, item in enumerate(value):
                    visit(schema["items"], item, f"{path}/{index}")
        elif isinstance(value, str):
            require(schema.get("minLength", 0) <= len(value) <= schema.get("maxLength", len(value)),
                    "invalid text length")
            if "pattern" in schema:
                require(re.search(schema["pattern"], value), "invalid pattern")
        elif type(value) is int:
            require(schema.get("minimum", value) <= value <= schema.get("maximum", value), "outside range")

    visit(root, data, name)
