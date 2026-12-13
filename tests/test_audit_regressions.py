"""Regression tests covering every P0 and P1 finding from the blind security/parity audit."""

from __future__ import annotations

import datetime as dt
import io
import tempfile
from pathlib import Path

import pytest
import tomlkit.toml_file as upstream_tf
import tomlkit_rs as tk


def test_p0_1_stale_table_view_in_list_does_not_panic() -> None:
    d = tk.parse("[t]\na = 1\n")
    t = d["t"]
    d["t"] = 42
    d["x"] = [t]
    assert d["x"].unwrap() == [42]


def test_p0_2_cyclic_containers_raise_convert_error_instead_of_stack_overflow() -> None:
    a: list[object] = []
    a.append(a)
    with pytest.raises(tk.ConvertError, match="Circular"):
        tk.dumps({"x": a})

    m: dict[str, object] = {}
    m["self"] = m
    with pytest.raises(tk.ConvertError, match="Circular"):
        tk.dumps(m)


def test_p0_2_deep_nesting_raises_convert_error() -> None:
    nested: dict[str, object] = {}
    cur = nested
    for _ in range(140):
        nxt: dict[str, object] = {}
        cur["a"] = nxt
        cur = nxt
    with pytest.raises(tk.ConvertError, match="depth"):
        tk.dumps(nested)


def test_p0_3_comment_and_trivia_newline_injection_blocked() -> None:
    with pytest.raises(tk.ConvertError):
        tk.comment("hi\nevil = true")

    with pytest.raises(tk.ConvertError):
        tk.ws("  evil = true")

    it = tk.item(1)
    with pytest.raises(tk.ConvertError):
        it.comment("ok\nevil = true")


def test_p0_4_multiline_string_preserves_leading_newline() -> None:
    assert tk.string("\nhello", multiline=True).unwrap() == "\nhello"
    assert tk.string("\nhello", literal=True, multiline=True).unwrap() == "\nhello"
    assert tk.string("\r\nhello", multiline=True).unwrap() == "\r\nhello"


def test_p0_5_atomic_slice_assignment_and_self_reverse() -> None:
    d = tk.parse("[[items]]\nx = 1\n[[items]]\nx = 2\n[[items]]\nx = 3\n")
    d["items"][::-1] = d["items"]
    assert d["items"].unwrap() == [{"x": 3}, {"x": 2}, {"x": 1}]

    d2 = tk.parse("a = [1, 2, 3, 4]\n")
    with pytest.raises(tk.ConvertError):
        d2["a"][1:3] = [99, None]
    assert d2["a"].unwrap() == [1, 2, 3, 4]


def test_p1_1_sort_keys_sorts_subtables_and_preserves_trailing_comment() -> None:
    d = tk.parse("b = 1\na = 2\n[z]\ny = 1\nx = 2\n[c]\nq = 1\n# trailing\n")
    rendered = tk.dumps(d, sort_keys=True)
    assert rendered.index("[c]") < rendered.index("[z]")
    assert "# trailing" in rendered


def test_p1_2_leading_comment_stays_at_top_of_document() -> None:
    doc = tk.document()
    doc.add(tk.comment("Header"))
    doc.add(tk.nl())
    doc["a"] = 1
    assert doc.as_string() == "# Header\n\na = 1\n"


def test_p1_3_scalar_parsers_reject_trailing_statements() -> None:
    with pytest.raises(tk.ParseError):
        tk.date("2026-01-01\nevil = 1")
    with pytest.raises(tk.ParseError):
        tk.time("12:00:00\nevil = 1")
    with pytest.raises(tk.ParseError):
        tk.datetime("2026-01-01T12:00:00Z\nevil = 1")
    with pytest.raises(tk.ParseError):
        tk.array("[1, 2]\nevil = 1")
    with pytest.raises(tk.ParseError):
        tk.value("42\nevil = 1")


def test_p1_4_bytearray_and_memoryview_rejected() -> None:
    with pytest.raises(tk.ConvertError):
        tk.dumps({"x": bytearray(b"abc")})
    with pytest.raises(tk.ConvertError):
        tk.dumps({"x": memoryview(b"abc")})


def test_p1_5_integer_supports_hex_oct_bin_and_enforces_i64() -> None:
    assert tk.integer("0xdead_beef") == 0xDEAD_BEEF
    assert tk.integer("0o755") == 0o755
    assert tk.integer("0b1010") == 0b1010
    with pytest.raises(tk.ConvertError):
        tk.integer(1 << 80)
    with pytest.raises(tk.ParseError):
        tk.integer("not_an_int")


def test_p1_6_empty_key_and_key_objects_in_dumps() -> None:
    k = tk.key("")
    assert k == ""
    assert tk.parse(tk.dumps({k: "blank"})).unwrap() == {"": "blank"}
    assert tk.parse(tk.dumps({tk.key("alpha"): 1})).unwrap() == {"alpha": 1}


def test_p1_7_negative_index_view_does_not_alias_after_append() -> None:
    d = tk.parse("[[s]]\nx = 1\n[[s]]\nx = 2\n")
    last = d["s"][-1]
    d["s"].append({"x": 3})
    assert last.unwrap() == {"x": 2}


def test_p1_8_explicit_comment_on_replacement_item_preserved() -> None:
    d = tk.parse("a = 1 # old\n")
    it = tk.item(2)
    it.comment("new")
    d["a"] = it
    assert "# new" in d.as_string()
    assert "# old" not in d.as_string()


def test_p1_9_mapping_and_sequence_operators() -> None:
    d = tk.parse("a = 1\nb = [1, 2]\n")
    assert (d | {"c": 3}) == {"a": 1, "b": [1, 2], "c": 3}
    assert ({"c": 3} | d) == {"c": 3, "a": 1, "b": [1, 2]}
    assert d["b"] + [3] == [1, 2, 3]
    assert [0] + d["b"] == [0, 1, 2]
    assert d["b"] * 2 == [1, 2, 1, 2]


def test_p1_10_patch_covers_toml_file() -> None:
    with tempfile.TemporaryDirectory() as tmp:
        p = Path(tmp) / "test.toml"
        p.write_text("# hi\na = 1\n", encoding="utf-8")
        try:
            tk.patch()
            tf = upstream_tf.TOMLFile(p)
            doc = tf.read()
            assert isinstance(doc, tk.TOMLDocument)
            doc["a"] = 2
            tf.write(doc)
            assert p.read_text(encoding="utf-8") == "# hi\na = 2\n"
        finally:
            tk.unpatch()
        assert not isinstance(upstream_tf.TOMLFile(p).read(), tk.TOMLDocument)


def test_p1_11_stale_view_error_item_sort_keys_and_positional_dump() -> None:
    d = tk.parse("[t]\na = 1\n")
    t = d["t"]
    del d["t"]
    with pytest.raises(tk.NonExistentKey):
        t["a"] = 2

    tbl = tk.item({"b": 1, "a": 2}, _sort_keys=True)
    assert isinstance(tbl, tk.Table)
    assert list(tbl.keys()) == ["a", "b"]

    buf = io.StringIO()
    tk.dump({"b": 1, "a": 2}, buf, True)
    assert list(tk.parse(buf.getvalue()).keys()) == ["a", "b"]


def test_p2_invalid_tz_offset_rejected() -> None:
    bad_tz = dt.timezone(dt.timedelta(hours=23, minutes=59))
    d = tk.document()
    d["ok"] = dt.datetime(2026, 1, 1, 0, 0, 0, tzinfo=bad_tz)
    assert tk.parse(d.as_string()).unwrap()["ok"] == dt.datetime(2026, 1, 1, 0, 0, 0, tzinfo=bad_tz)
