from __future__ import annotations

import copy
import datetime as dt
import io
import math
from collections.abc import MutableMapping, MutableSequence

import pytest
import tomlkit as upstream
import tomlkit_rs as tk


def test_style_comment_order_preservation_on_mutation() -> None:
    src = (
        "# Top-level header comment\n"
        "\n"
        "[tool.poetry]\n"
        'name = "demo" # package name\n'
        'version = "0.1.0" # bump here\n'
        "\n"
        "[tool.poetry.dependencies]\n"
        'python = "^3.11"\n'
        'requests = { version = "^2.32", optional = true } # inline comment\n'
    )
    doc = tk.parse(src)
    assert isinstance(doc, MutableMapping)
    assert isinstance(doc["tool"]["poetry"], MutableMapping)
    doc["tool"]["poetry"]["version"] = "0.2.0"
    doc["tool"]["poetry"]["dependencies"]["requests"]["optional"] = False

    expected = (
        "# Top-level header comment\n"
        "\n"
        "[tool.poetry]\n"
        'name = "demo" # package name\n'
        'version = "0.2.0" # bump here\n'
        "\n"
        "[tool.poetry.dependencies]\n"
        'python = "^3.11"\n'
        'requests = { version = "^2.32", optional = false } # inline comment\n'
    )
    assert doc.as_string() == expected
    assert str(doc) == expected
    assert tk.dumps(doc) == expected


def test_constructors_and_builder_api() -> None:
    doc = tk.document()
    doc.add(tk.comment("Generated config"))
    doc.add(tk.nl())

    pkg = tk.table()
    pkg["name"] = "tomlkit-rs"
    pkg["version"] = "0.1.0"
    pkg["raw"] = tk.string(r"C:\Users\demo", literal=True)
    pkg["count"] = tk.integer("42")
    pkg["ratio"] = tk.float_("3.14")
    pkg["enabled"] = tk.boolean("true")
    pkg["released"] = tk.date("2026-12-13")
    pkg["at"] = tk.time("14:30:00")
    pkg["ts"] = tk.datetime("2026-12-13T14:30:00Z")

    inline = tk.inline_table()
    inline["x"] = 1
    inline["y"] = 2
    pkg["point"] = inline

    tags = tk.array()
    tags.append("rust")
    tags.append("pyo3")
    tags.multiline(True)
    pkg["tags"] = tags

    doc["package"] = pkg

    servers = tk.aot()
    s1 = tk.table()
    s1["host"] = "alpha"
    s2 = tk.table()
    s2["host"] = "beta"
    servers.append(s1)
    servers.append(s2)
    doc["servers"] = servers

    rendered = doc.as_string()
    reparsed = tk.parse(rendered).unwrap()
    assert reparsed["package"]["name"] == "tomlkit-rs"
    assert reparsed["package"]["raw"] == r"C:\Users\demo"
    assert reparsed["package"]["count"] == 42
    assert reparsed["package"]["enabled"] is True
    assert reparsed["package"]["released"] == dt.date(2026, 12, 13)
    assert reparsed["package"]["at"] == dt.time(14, 30, 0)
    assert reparsed["package"]["ts"] == dt.datetime(2026, 12, 13, 14, 30, 0, tzinfo=dt.timezone.utc)
    assert reparsed["package"]["point"] == {"x": 1, "y": 2}
    assert reparsed["package"]["tags"] == ["rust", "pyo3"]
    assert reparsed["servers"] == [{"host": "alpha"}, {"host": "beta"}]


def test_super_table_and_item_helpers() -> None:
    doc = tk.document()
    tool = tk.table(is_super_table=True)
    assert tool.is_super_table() is True
    ruff = tk.table()
    ruff["line-length"] = 100
    tool["ruff"] = ruff
    doc["tool"] = tool

    text = doc.as_string()
    assert "[tool.ruff]" in text
    assert "\n[tool]\n" not in text

    it = tk.item({"a": [1, 2, 3]})
    assert it.unwrap() == {"a": [1, 2, 3]}
    assert tk.value("[1, 2, 3]").unwrap() == [1, 2, 3]
    assert tk.array("[10, 20]").unwrap() == [10, 20]
    assert tk.ws("  ").as_string() == "  "
    assert tk.key("foo") == "foo"


def test_mapping_and_sequence_protocols() -> None:
    doc = tk.parse("a = 1\nb = [10, 20, 30, 40]\n")
    assert list(doc.keys()) == ["a", "b"]
    assert "a" in doc and "missing" not in doc
    assert doc.get("missing", 99) == 99
    assert doc.setdefault("c", 3) == 3
    assert doc.pop("a") == 1
    assert "a" not in doc

    arr = doc["b"]
    assert isinstance(arr, MutableSequence)
    assert arr[-1] == 40
    assert arr[1:3] == [20, 30]
    arr[1:3] = [200, 250, 300]
    assert arr == [10, 200, 250, 300, 40]
    del arr[1:3]
    assert arr == [10, 300, 40]
    arr.insert(0, 5)
    assert arr == [5, 10, 300, 40]
    assert arr.pop() == 40
    assert arr == [5, 10, 300]

    # Self-grafting must not deadlock.
    doc["b_copy"] = doc["b"]
    assert doc["b_copy"] == [5, 10, 300]

    # Copy / deepcopy produces independent document.
    cloned = copy.deepcopy(doc)
    cloned["c"] = 999
    assert doc["c"] == 3
    assert cloned["c"] == 999


def test_load_dump_bytes_and_sort_keys() -> None:
    raw = b'b = 2\na = 1\n[z]\ny = 1\nx = 2\n'
    doc = tk.load(io.BytesIO(raw))
    assert doc.unwrap() == {"b": 2, "a": 1, "z": {"y": 1, "x": 2}}

    buf = io.StringIO()
    tk.dump(doc, buf, sort_keys=True)
    sorted_doc = tk.parse(buf.getvalue())
    assert list(sorted_doc.keys()) == ["a", "b", "z"]
    assert list(sorted_doc["z"].keys()) == ["x", "y"]

    plain_toml = tk.dumps({"b": 1, "a": 2}, sort_keys=True)
    assert list(tk.parse(plain_toml).keys()) == ["a", "b"]


def test_exceptions_subclass_upstream_tomlkit() -> None:
    with pytest.raises(tk.ParseError) as exc_info:
        tk.parse("broken = [1, 2")
    assert isinstance(exc_info.value, upstream.exceptions.ParseError)
    assert isinstance(exc_info.value, upstream.exceptions.TOMLKitError)

    with pytest.raises(tk.ParseError):
        tk.parse(b"\xff\xfe invalid utf8")

    doc = tk.parse("a = 1\n")
    with pytest.raises(tk.NonExistentKey) as key_exc:
        _ = doc["nope"]
    assert isinstance(key_exc.value, KeyError)
    assert isinstance(key_exc.value, upstream.exceptions.NonExistentKey)

    with pytest.raises(tk.KeyAlreadyPresent) as dup_exc:
        doc.add("a", 2)
    assert isinstance(dup_exc.value, upstream.exceptions.KeyAlreadyPresent)

    with pytest.raises(tk.ConvertError) as conv_exc:
        doc["bad"] = None
    assert isinstance(conv_exc.value, upstream.exceptions.ConvertError)

    with pytest.raises(tk.ConvertError):
        doc["huge"] = 1 << 80


def test_patch_and_unpatch_roundtrip() -> None:
    orig_parse = upstream.parse
    assert not tk.is_patched()
    try:
        tk.patch()
        assert tk.is_patched()
        # Idempotent second patch() call.
        tk.patch()
        doc = upstream.parse("# hi\nx = 1\n")
        assert isinstance(doc, tk.TOMLDocument)
        doc["x"] = 2
        assert doc.as_string() == "# hi\nx = 2\n"
    finally:
        tk.unpatch()
    assert not tk.is_patched()
    assert upstream.parse is orig_parse


def test_special_floats() -> None:
    doc = tk.parse("a = inf\nb = -inf\nc = nan\n")
    assert math.isinf(doc["a"]) and doc["a"] > 0
    assert math.isinf(doc["b"]) and doc["b"] < 0
    assert math.isnan(doc["c"])
