use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use pyo3::create_exception;
use pyo3::exceptions::{PyIndexError, PyKeyError, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{
    PyBool, PyByteArray, PyBytes, PyDict, PyFloat, PyInt, PyList, PyMapping, PySequence, PyString,
    PyTuple,
};
use toml_edit::{
    Array, ArrayOfTables, Date, Datetime, DocumentMut, InlineTable, Item, Offset, Table, Time,
    Value,
};

use crate::core::{self, CoreError, NodeKind, NodeRef, PathSegment, MAX_DEPTH};

create_exception!(_core, CoreParseError, PyValueError);
create_exception!(_core, CoreConvertError, PyTypeError);

fn core_err_to_py(err: CoreError) -> PyErr {
    match err {
        CoreError::Parse(msg) => CoreParseError::new_err(msg),
        CoreError::KeyNotFound(key) => PyKeyError::new_err(key),
        CoreError::IndexOutOfBounds(idx) => {
            PyIndexError::new_err(format!("Index {idx} out of range"))
        }
        CoreError::TypeError(msg) => PyTypeError::new_err(msg),
        CoreError::AlreadyPresent(key) => {
            PyValueError::new_err(format!("Key \"{key}\" already exists."))
        }
        CoreError::ConvertError(msg) => CoreConvertError::new_err(msg),
    }
}

fn decode_toml_input<'a>(obj: &'a Bound<'_, PyAny>) -> PyResult<std::borrow::Cow<'a, str>> {
    if let Ok(s) = obj.cast::<PyString>() {
        return Ok(std::borrow::Cow::Owned(s.extract::<String>()?));
    }
    if let Ok(b) = obj.cast::<PyBytes>() {
        let text = std::str::from_utf8(b.as_bytes())
            .map_err(|e| CoreParseError::new_err(format!("Invalid UTF-8 in TOML input: {e}")))?;
        return Ok(std::borrow::Cow::Owned(text.to_string()));
    }
    Err(PyTypeError::new_err("Expected str or bytes for TOML input"))
}

fn extract_key_str(obj: &Bound<'_, PyAny>) -> PyResult<String> {
    if let Ok(s) = obj.cast::<PyString>() {
        return s.extract::<String>();
    }
    if let Ok(key_attr) = obj.getattr("key") {
        if let Ok(s) = key_attr.cast::<PyString>() {
            return s.extract::<String>();
        }
    }
    Err(CoreConvertError::new_err("TOML table keys must be strings"))
}

fn is_binary_buffer(py: Python<'_>, obj: &Bound<'_, PyAny>) -> PyResult<bool> {
    if obj.is_instance_of::<PyBytes>() || obj.is_instance_of::<PyByteArray>() {
        return Ok(true);
    }
    let builtins = py.import("builtins")?;
    let mv_cls = builtins.getattr("memoryview")?;
    obj.is_instance(&mv_cls)
}

fn parse_path(path: &Bound<'_, PyTuple>) -> PyResult<Vec<PathSegment>> {
    let mut out = Vec::with_capacity(path.len());
    for elem in path.iter() {
        if let Ok(k) = elem.cast::<PyString>() {
            out.push(PathSegment::Key(k.extract::<String>()?));
        } else if let Ok(i) = elem.extract::<isize>() {
            out.push(PathSegment::Index(i));
        } else {
            return Err(PyTypeError::new_err("Path segments must be str or int"));
        }
    }
    Ok(out)
}

fn toml_datetime_to_py(py: Python<'_>, dt: &Datetime) -> PyResult<Py<PyAny>> {
    let datetime_mod = py.import("datetime")?;
    match (dt.date, dt.time, dt.offset) {
        (Some(d), Some(t), offset) => {
            let second = t.second.unwrap_or(0);
            let microsecond = t.nanosecond.unwrap_or(0) / 1_000;
            let tzinfo: Py<PyAny> = match offset {
                Some(Offset::Z) => datetime_mod.getattr("timezone")?.getattr("utc")?.unbind(),
                Some(Offset::Custom { minutes }) => {
                    let td = datetime_mod
                        .getattr("timedelta")?
                        .call1((0, (minutes as i32) * 60))?;
                    datetime_mod.getattr("timezone")?.call1((td,))?.unbind()
                }
                None => py.None(),
            };
            let obj = datetime_mod.getattr("datetime")?.call1((
                d.year,
                d.month,
                d.day,
                t.hour,
                t.minute,
                second,
                microsecond,
                tzinfo,
            ))?;
            Ok(obj.unbind())
        }
        (Some(d), None, _) => {
            let obj = datetime_mod
                .getattr("date")?
                .call1((d.year, d.month, d.day))?;
            Ok(obj.unbind())
        }
        (None, Some(t), _) => {
            let second = t.second.unwrap_or(0);
            let microsecond = t.nanosecond.unwrap_or(0) / 1_000;
            let obj =
                datetime_mod
                    .getattr("time")?
                    .call1((t.hour, t.minute, second, microsecond))?;
            Ok(obj.unbind())
        }
        (None, None, _) => Err(CoreConvertError::new_err("Empty TOML datetime")),
    }
}

fn value_to_py(py: Python<'_>, val: &Value, depth: usize) -> PyResult<Py<PyAny>> {
    if depth > MAX_DEPTH {
        return Err(CoreConvertError::new_err(format!(
            "Maximum nesting depth ({MAX_DEPTH}) exceeded"
        )));
    }
    match val {
        Value::String(s) => Ok(PyString::new(py, s.value()).into_any().unbind()),
        Value::Integer(i) => Ok((*i.value()).into_pyobject(py)?.into_any().unbind()),
        Value::Float(f) => Ok((*f.value()).into_pyobject(py)?.into_any().unbind()),
        Value::Boolean(b) => Ok(PyBool::new(py, *b.value()).to_owned().into_any().unbind()),
        Value::Datetime(dt) => toml_datetime_to_py(py, dt.value()),
        Value::Array(arr) => {
            let list = PyList::empty(py);
            for elem in arr.iter() {
                list.append(value_to_py(py, elem, depth + 1)?)?;
            }
            Ok(list.into_any().unbind())
        }
        Value::InlineTable(tbl) => {
            let dict = PyDict::new(py);
            for (k, v) in tbl.iter() {
                dict.set_item(k, value_to_py(py, v, depth + 1)?)?;
            }
            Ok(dict.into_any().unbind())
        }
    }
}

fn table_to_py(py: Python<'_>, tbl: &Table, depth: usize) -> PyResult<Py<PyAny>> {
    if depth > MAX_DEPTH {
        return Err(CoreConvertError::new_err(format!(
            "Maximum nesting depth ({MAX_DEPTH}) exceeded"
        )));
    }
    let dict = PyDict::new(py);
    for (k, v) in tbl.iter() {
        dict.set_item(k, item_to_py(py, v, depth + 1)?)?;
    }
    Ok(dict.into_any().unbind())
}

fn item_to_py(py: Python<'_>, item: &Item, depth: usize) -> PyResult<Py<PyAny>> {
    if depth > MAX_DEPTH {
        return Err(CoreConvertError::new_err(format!(
            "Maximum nesting depth ({MAX_DEPTH}) exceeded"
        )));
    }
    match item {
        Item::Value(v) => value_to_py(py, v, depth + 1),
        Item::Table(t) => table_to_py(py, t, depth + 1),
        Item::ArrayOfTables(aot) => {
            let list = PyList::empty(py);
            for t in aot.iter() {
                list.append(table_to_py(py, t, depth + 1)?)?;
            }
            Ok(list.into_any().unbind())
        }
        Item::None => Ok(py.None()),
    }
}

fn py_datetime_to_toml(py: Python<'_>, obj: &Bound<'_, PyAny>) -> PyResult<Option<Datetime>> {
    let datetime_mod = py.import("datetime")?;
    let dt_cls = datetime_mod.getattr("datetime")?;
    let date_cls = datetime_mod.getattr("date")?;
    let time_cls = datetime_mod.getattr("time")?;

    if obj.is_instance(&dt_cls)? {
        let year: u16 = obj.getattr("year")?.extract()?;
        let month: u8 = obj.getattr("month")?.extract()?;
        let day: u8 = obj.getattr("day")?.extract()?;
        let hour: u8 = obj.getattr("hour")?.extract()?;
        let minute: u8 = obj.getattr("minute")?.extract()?;
        let second: u8 = obj.getattr("second")?.extract()?;
        let microsecond: u32 = obj.getattr("microsecond")?.extract()?;
        let tzinfo = obj.getattr("tzinfo")?;
        let offset = if tzinfo.is_none() {
            None
        } else {
            let utcoff = obj.call_method0("utcoffset")?;
            if utcoff.is_none() {
                None
            } else {
                let total_secs: f64 = utcoff.call_method0("total_seconds")?.extract()?;
                let mins = (total_secs / 60.0).round() as i32;
                if mins.abs() >= 1440 {
                    return Err(CoreConvertError::new_err(format!(
                        "Timezone offset out of valid TOML range (-23:59..+23:59): {mins} minutes"
                    )));
                }
                if mins == 0 {
                    Some(Offset::Z)
                } else {
                    Some(Offset::Custom {
                        minutes: mins as i16,
                    })
                }
            }
        };
        return Ok(Some(Datetime {
            date: Some(Date { year, month, day }),
            time: Some(Time {
                hour,
                minute,
                second: Some(second),
                nanosecond: (microsecond > 0).then_some(microsecond * 1_000),
            }),
            offset,
        }));
    }
    if obj.is_instance(&date_cls)? {
        let year: u16 = obj.getattr("year")?.extract()?;
        let month: u8 = obj.getattr("month")?.extract()?;
        let day: u8 = obj.getattr("day")?.extract()?;
        return Ok(Some(Datetime {
            date: Some(Date { year, month, day }),
            time: None,
            offset: None,
        }));
    }
    if obj.is_instance(&time_cls)? {
        let hour: u8 = obj.getattr("hour")?.extract()?;
        let minute: u8 = obj.getattr("minute")?.extract()?;
        let second: u8 = obj.getattr("second")?.extract()?;
        let microsecond: u32 = obj.getattr("microsecond")?.extract()?;
        return Ok(Some(Datetime {
            date: None,
            time: Some(Time {
                hour,
                minute,
                second: Some(second),
                nanosecond: (microsecond > 0).then_some(microsecond * 1_000),
            }),
            offset: None,
        }));
    }
    Ok(None)
}

fn py_to_value(
    py: Python<'_>,
    obj: &Bound<'_, PyAny>,
    depth: usize,
    seen: &mut HashSet<usize>,
) -> PyResult<Value> {
    if depth > MAX_DEPTH {
        return Err(CoreConvertError::new_err(format!(
            "Maximum nesting depth ({MAX_DEPTH}) exceeded"
        )));
    }
    if obj.is_none() {
        return Err(CoreConvertError::new_err("None is not a valid TOML value"));
    }
    if obj.is_instance_of::<PyBool>() {
        return Ok(Value::from(obj.extract::<bool>()?));
    }
    if obj.is_instance_of::<PyInt>() {
        let n: i64 = obj
            .extract()
            .map_err(|_| CoreConvertError::new_err("Integer out of 64-bit signed TOML range"))?;
        return Ok(Value::from(n));
    }
    if obj.is_instance_of::<PyFloat>() {
        return Ok(Value::from(obj.extract::<f64>()?));
    }
    if let Ok(s) = obj.cast::<PyString>() {
        return Ok(Value::from(s.extract::<String>()?));
    }
    if is_binary_buffer(py, obj)? {
        return Err(CoreConvertError::new_err(
            "Binary buffers (bytes/bytearray/memoryview) are not valid TOML values",
        ));
    }
    if let Some(dt) = py_datetime_to_toml(py, obj)? {
        return Ok(Value::from(dt));
    }
    if let (Ok(src_doc_any), Ok(src_path_any)) = (obj.getattr("_doc"), obj.getattr("_path")) {
        if let (Ok(src_doc), Ok(src_path_tuple)) = (
            src_doc_any.extract::<PyRef<'_, PyDocument>>(),
            src_path_any.cast::<PyTuple>(),
        ) {
            let segs = parse_path(src_path_tuple)?;
            let item = {
                let guard = src_doc
                    .inner
                    .lock()
                    .map_err(|_| PyValueError::new_err("Internal lock poisoned"))?;
                core::clone_node_as_item(&guard, &segs).map_err(core_err_to_py)?
            };
            return match item {
                Item::Value(v) => Ok(v),
                Item::Table(t) => Ok(Value::InlineTable(t.into_inline_table())),
                Item::ArrayOfTables(aot) => {
                    let mut arr = Array::new();
                    for t in aot.into_iter() {
                        arr.push(Value::InlineTable(t.into_inline_table()));
                    }
                    Ok(Value::Array(arr))
                }
                Item::None => Err(CoreConvertError::new_err("Cannot convert empty item")),
            };
        }
    }
    let ptr = obj.as_ptr() as usize;
    if let Ok(mapping) = obj.cast::<PyMapping>() {
        if !seen.insert(ptr) {
            return Err(CoreConvertError::new_err("Circular reference detected"));
        }
        let mut tbl = InlineTable::new();
        let res = (|| -> PyResult<()> {
            for item in mapping.items()?.iter() {
                let pair = item.cast::<PyTuple>()?;
                let k = extract_key_str(&pair.get_item(0)?)?;
                let v = py_to_value(py, &pair.get_item(1)?, depth + 1, seen)?;
                tbl.insert(k, v);
            }
            Ok(())
        })();
        seen.remove(&ptr);
        res?;
        return Ok(Value::InlineTable(tbl));
    }
    if let Ok(seq) = obj.cast::<PySequence>() {
        if !seen.insert(ptr) {
            return Err(CoreConvertError::new_err("Circular reference detected"));
        }
        let mut arr = Array::new();
        let res = (|| -> PyResult<()> {
            for elem in seq.try_iter()? {
                let elem = elem?;
                arr.push(py_to_value(py, &elem, depth + 1, seen)?);
            }
            Ok(())
        })();
        seen.remove(&ptr);
        res?;
        return Ok(Value::Array(arr));
    }
    Err(CoreConvertError::new_err(format!(
        "Cannot convert Python type {} to TOML",
        obj.get_type().name()?
    )))
}

fn py_to_item(
    py: Python<'_>,
    obj: &Bound<'_, PyAny>,
    depth: usize,
    seen: &mut HashSet<usize>,
) -> PyResult<Item> {
    if depth > MAX_DEPTH {
        return Err(CoreConvertError::new_err(format!(
            "Maximum nesting depth ({MAX_DEPTH}) exceeded"
        )));
    }
    if let (Ok(src_doc_any), Ok(src_path_any)) = (obj.getattr("_doc"), obj.getattr("_path")) {
        if let (Ok(src_doc), Ok(src_path_tuple)) = (
            src_doc_any.extract::<PyRef<'_, PyDocument>>(),
            src_path_any.cast::<PyTuple>(),
        ) {
            let segs = parse_path(src_path_tuple)?;
            let guard = src_doc
                .inner
                .lock()
                .map_err(|_| PyValueError::new_err("Internal lock poisoned"))?;
            return core::clone_node_as_item(&guard, &segs).map_err(core_err_to_py);
        }
    }
    if obj.is_none() {
        return Err(CoreConvertError::new_err("None is not a valid TOML value"));
    }
    if obj.is_instance_of::<PyBool>()
        || obj.is_instance_of::<PyInt>()
        || obj.is_instance_of::<PyFloat>()
        || obj.is_instance_of::<PyString>()
    {
        return Ok(Item::Value(py_to_value(py, obj, depth, seen)?));
    }
    if is_binary_buffer(py, obj)? {
        return Err(CoreConvertError::new_err(
            "Binary buffers (bytes/bytearray/memoryview) are not valid TOML values",
        ));
    }
    if let Some(dt) = py_datetime_to_toml(py, obj)? {
        return Ok(Item::Value(Value::from(dt)));
    }
    let ptr = obj.as_ptr() as usize;
    if let Ok(mapping) = obj.cast::<PyMapping>() {
        if !seen.insert(ptr) {
            return Err(CoreConvertError::new_err("Circular reference detected"));
        }
        let mut tbl = Table::new();
        let res = (|| -> PyResult<()> {
            for entry in mapping.items()?.iter() {
                let pair = entry.cast::<PyTuple>()?;
                let k = extract_key_str(&pair.get_item(0)?)?;
                let v = py_to_item(py, &pair.get_item(1)?, depth + 1, seen)?;
                tbl.insert(&k, v);
            }
            Ok(())
        })();
        seen.remove(&ptr);
        res?;
        return Ok(Item::Table(tbl));
    }
    if let Ok(seq) = obj.cast::<PySequence>() {
        if !seen.insert(ptr) {
            return Err(CoreConvertError::new_err("Circular reference detected"));
        }
        let converted: PyResult<Vec<Item>> = (|| {
            let mut out = Vec::new();
            for elem in seq.try_iter()? {
                let elem = elem?;
                out.push(py_to_item(py, &elem, depth + 1, seen)?);
            }
            Ok(out)
        })();
        seen.remove(&ptr);
        let items = converted?;
        // Convert to ArrayOfTables only if non-empty and every converted item is a Table/InlineTable.
        let all_tables = !items.is_empty()
            && items
                .iter()
                .all(|it| matches!(it, Item::Table(_) | Item::Value(Value::InlineTable(_))));
        if all_tables {
            let mut aot = ArrayOfTables::new();
            for sub in items {
                match sub {
                    Item::Table(t) => aot.push(t),
                    Item::Value(Value::InlineTable(it)) => aot.push(it.into_table()),
                    _ => {}
                }
            }
            return Ok(Item::ArrayOfTables(aot));
        }
        let mut arr = Array::new();
        for sub in items {
            let val = match sub {
                Item::Value(v) => v,
                Item::Table(t) => Value::InlineTable(t.into_inline_table()),
                Item::ArrayOfTables(aot) => {
                    let mut nested = Array::new();
                    for t in aot.into_iter() {
                        nested.push(Value::InlineTable(t.into_inline_table()));
                    }
                    Value::Array(nested)
                }
                Item::None => {
                    return Err(CoreConvertError::new_err(
                        "Cannot convert empty item inside array",
                    ))
                }
            };
            arr.push(val);
        }
        return Ok(Item::Value(Value::Array(arr)));
    }
    Err(CoreConvertError::new_err(format!(
        "Cannot convert Python type {} to TOML",
        obj.get_type().name()?
    )))
}

#[pyclass(name = "Document", module = "tomlkit_rs._core")]
pub struct PyDocument {
    inner: Arc<Mutex<DocumentMut>>,
}

impl PyDocument {
    fn from_doc(doc: DocumentMut) -> Self {
        Self {
            inner: Arc::new(Mutex::new(doc)),
        }
    }
}

#[pymethods]
impl PyDocument {
    #[staticmethod]
    fn new_empty() -> Self {
        Self::from_doc(DocumentMut::new())
    }

    #[staticmethod]
    #[pyo3(signature = (is_super_table=false))]
    fn new_table(is_super_table: bool) -> Self {
        Self::from_doc(core::new_table_doc(is_super_table))
    }

    #[staticmethod]
    fn new_inline_table() -> Self {
        Self::from_doc(core::new_inline_table_doc())
    }

    #[staticmethod]
    fn new_array() -> Self {
        Self::from_doc(core::new_array_doc())
    }

    #[staticmethod]
    fn new_aot() -> Self {
        Self::from_doc(core::new_aot_doc())
    }

    #[staticmethod]
    #[pyo3(signature = (text, literal=false, multiline=false))]
    fn new_string(text: &str, literal: bool, multiline: bool) -> Self {
        let mut doc = DocumentMut::new();
        let val = core::make_formatted_string(text, literal, multiline);
        doc.insert("_", Item::Value(val));
        Self::from_doc(doc)
    }

    #[staticmethod]
    fn new_value(py: Python<'_>, value: &Bound<'_, PyAny>) -> PyResult<Self> {
        let mut seen = HashSet::new();
        let item = py_to_item(py, value, 0, &mut seen)?;
        let mut doc = DocumentMut::new();
        doc.insert("_", item);
        Ok(Self::from_doc(doc))
    }

    fn clone_doc(&self) -> PyResult<Self> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| PyValueError::new_err("Internal lock poisoned"))?;
        Ok(Self::from_doc(guard.clone()))
    }

    fn as_string(&self, path: &Bound<'_, PyTuple>) -> PyResult<String> {
        let segs = parse_path(path)?;
        let guard = self
            .inner
            .lock()
            .map_err(|_| PyValueError::new_err("Internal lock poisoned"))?;
        core::node_as_string(&guard, &segs).map_err(core_err_to_py)
    }

    fn node_kind(&self, path: &Bound<'_, PyTuple>) -> PyResult<&'static str> {
        let segs = parse_path(path)?;
        let guard = self
            .inner
            .lock()
            .map_err(|_| PyValueError::new_err("Internal lock poisoned"))?;
        let node = core::get_node(&guard, &segs).map_err(core_err_to_py)?;
        Ok(node.kind().map_err(core_err_to_py)?.as_str())
    }

    fn keys(&self, path: &Bound<'_, PyTuple>) -> PyResult<Vec<String>> {
        let segs = parse_path(path)?;
        let guard = self
            .inner
            .lock()
            .map_err(|_| PyValueError::new_err("Internal lock poisoned"))?;
        core::node_keys(&guard, &segs).map_err(core_err_to_py)
    }

    fn len(&self, path: &Bound<'_, PyTuple>) -> PyResult<usize> {
        let segs = parse_path(path)?;
        let guard = self
            .inner
            .lock()
            .map_err(|_| PyValueError::new_err("Internal lock poisoned"))?;
        core::node_len(&guard, &segs).map_err(core_err_to_py)
    }

    fn contains_key(&self, path: &Bound<'_, PyTuple>, key: &str) -> PyResult<bool> {
        let segs = parse_path(path)?;
        let guard = self
            .inner
            .lock()
            .map_err(|_| PyValueError::new_err("Internal lock poisoned"))?;
        core::node_contains_key(&guard, &segs, key).map_err(core_err_to_py)
    }

    /// Clones leaf values before dropping the mutex lock so Python C-API calls never execute
    /// while holding `self.inner.lock()`.
    fn get_child(
        &self,
        py: Python<'_>,
        path: &Bound<'_, PyTuple>,
    ) -> PyResult<(String, Py<PyAny>)> {
        let segs = parse_path(path)?;
        let (kind, cloned_val) = {
            let guard = self
                .inner
                .lock()
                .map_err(|_| PyValueError::new_err("Internal lock poisoned"))?;
            let node = core::get_node(&guard, &segs).map_err(core_err_to_py)?;
            let kind = node.kind().map_err(core_err_to_py)?;
            let val = match (kind, node) {
                (NodeKind::Value, NodeRef::Item(Item::Value(v)))
                | (NodeKind::Value, NodeRef::Value(v)) => Some(v.clone()),
                _ => None,
            };
            (kind, val)
        };
        match cloned_val {
            Some(v) => Ok((kind.as_str().to_string(), value_to_py(py, &v, 0)?)),
            None => Ok((kind.as_str().to_string(), py.None())),
        }
    }

    /// Clones the target subtree before releasing the mutex lock so Python allocation / imports
    /// never run while holding `self.inner.lock()`.
    fn unwrap(&self, py: Python<'_>, path: &Bound<'_, PyTuple>) -> PyResult<Py<PyAny>> {
        let segs = parse_path(path)?;
        let cloned = {
            let guard = self
                .inner
                .lock()
                .map_err(|_| PyValueError::new_err("Internal lock poisoned"))?;
            core::clone_node_as_item(&guard, &segs).map_err(core_err_to_py)?
        };
        item_to_py(py, &cloned, 0)
    }

    fn set_key(
        &self,
        py: Python<'_>,
        path: &Bound<'_, PyTuple>,
        key: &str,
        value: &Bound<'_, PyAny>,
    ) -> PyResult<()> {
        let segs = parse_path(path)?;
        let mut seen = HashSet::new();
        let new_item = py_to_item(py, value, 0, &mut seen)?;
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| PyValueError::new_err("Internal lock poisoned"))?;
        core::set_key(&mut guard, &segs, key, new_item).map_err(core_err_to_py)
    }

    fn del_key(&self, path: &Bound<'_, PyTuple>, key: &str) -> PyResult<()> {
        let segs = parse_path(path)?;
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| PyValueError::new_err("Internal lock poisoned"))?;
        core::del_key(&mut guard, &segs, key).map_err(core_err_to_py)
    }

    fn clear(&self, path: &Bound<'_, PyTuple>) -> PyResult<()> {
        let segs = parse_path(path)?;
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| PyValueError::new_err("Internal lock poisoned"))?;
        core::clear_node(&mut guard, &segs).map_err(core_err_to_py)
    }

    fn seq_push(
        &self,
        py: Python<'_>,
        path: &Bound<'_, PyTuple>,
        value: &Bound<'_, PyAny>,
    ) -> PyResult<()> {
        let segs = parse_path(path)?;
        let mut seen = HashSet::new();
        let item = py_to_item(py, value, 0, &mut seen)?;
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| PyValueError::new_err("Internal lock poisoned"))?;
        core::seq_push(&mut guard, &segs, item).map_err(core_err_to_py)
    }

    fn seq_insert(
        &self,
        py: Python<'_>,
        path: &Bound<'_, PyTuple>,
        index: isize,
        value: &Bound<'_, PyAny>,
    ) -> PyResult<()> {
        let segs = parse_path(path)?;
        let mut seen = HashSet::new();
        let item = py_to_item(py, value, 0, &mut seen)?;
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| PyValueError::new_err("Internal lock poisoned"))?;
        core::seq_insert(&mut guard, &segs, index, item).map_err(core_err_to_py)
    }

    fn seq_set(
        &self,
        py: Python<'_>,
        path: &Bound<'_, PyTuple>,
        index: isize,
        value: &Bound<'_, PyAny>,
    ) -> PyResult<()> {
        let segs = parse_path(path)?;
        let mut seen = HashSet::new();
        let item = py_to_item(py, value, 0, &mut seen)?;
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| PyValueError::new_err("Internal lock poisoned"))?;
        core::seq_set(&mut guard, &segs, index, item).map_err(core_err_to_py)
    }

    fn seq_set_slice(
        &self,
        py: Python<'_>,
        path: &Bound<'_, PyTuple>,
        indices: Vec<usize>,
        insert_at: usize,
        extended: bool,
        values: &Bound<'_, PyList>,
    ) -> PyResult<()> {
        let segs = parse_path(path)?;
        // Convert ALL values before locking so self-slicing (`aot[::-1] = aot`) and errors are atomic.
        let mut items = Vec::with_capacity(values.len());
        for elem in values.iter() {
            let mut seen = HashSet::new();
            items.push(py_to_item(py, &elem, 0, &mut seen)?);
        }
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| PyValueError::new_err("Internal lock poisoned"))?;
        core::seq_set_slice(&mut guard, &segs, &indices, insert_at, extended, items)
            .map_err(core_err_to_py)
    }

    fn seq_del(&self, path: &Bound<'_, PyTuple>, index: isize) -> PyResult<()> {
        let segs = parse_path(path)?;
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| PyValueError::new_err("Internal lock poisoned"))?;
        core::seq_del(&mut guard, &segs, index).map_err(core_err_to_py)
    }

    fn array_multiline(&self, path: &Bound<'_, PyTuple>, multiline: bool) -> PyResult<()> {
        let segs = parse_path(path)?;
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| PyValueError::new_err("Internal lock poisoned"))?;
        core::array_set_multiline(&mut guard, &segs, multiline).map_err(core_err_to_py)
    }

    fn add_trivia(&self, path: &Bound<'_, PyTuple>, text: &str) -> PyResult<()> {
        let segs = parse_path(path)?;
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| PyValueError::new_err("Internal lock poisoned"))?;
        core::add_trivia(&mut guard, &segs, text).map_err(core_err_to_py)
    }

    fn set_inline_comment(&self, path: &Bound<'_, PyTuple>, comment: &str) -> PyResult<()> {
        let segs = parse_path(path)?;
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| PyValueError::new_err("Internal lock poisoned"))?;
        core::set_inline_comment(&mut guard, &segs, comment).map_err(core_err_to_py)
    }

    fn set_super_table(&self, path: &Bound<'_, PyTuple>, is_super: bool) -> PyResult<()> {
        let segs = parse_path(path)?;
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| PyValueError::new_err("Internal lock poisoned"))?;
        core::set_super_table(&mut guard, &segs, is_super).map_err(core_err_to_py)
    }

    fn is_super_table(&self, path: &Bound<'_, PyTuple>) -> PyResult<bool> {
        let segs = parse_path(path)?;
        let guard = self
            .inner
            .lock()
            .map_err(|_| PyValueError::new_err("Internal lock poisoned"))?;
        core::is_super_table(&guard, &segs).map_err(core_err_to_py)
    }

    fn sort_keys(&self, path: &Bound<'_, PyTuple>) -> PyResult<()> {
        let segs = parse_path(path)?;
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| PyValueError::new_err("Internal lock poisoned"))?;
        match core::get_node_mut(&mut guard, &segs).map_err(core_err_to_py)? {
            core::NodeMut::Item(Item::Table(t)) | core::NodeMut::Table(t) => {
                core::sort_table_recursive(t).map_err(core_err_to_py)
            }
            _ => Err(PyTypeError::new_err("sort_keys requires a table")),
        }
    }
}

#[pyfunction]
fn parse(input: &Bound<'_, PyAny>) -> PyResult<PyDocument> {
    let text = decode_toml_input(input)?;
    let doc = core::parse_document(&text).map_err(core_err_to_py)?;
    Ok(PyDocument::from_doc(doc))
}

#[pyfunction]
fn parse_value(raw: &str) -> PyResult<PyDocument> {
    let val = core::parse_standalone_value(raw).map_err(core_err_to_py)?;
    let mut doc = DocumentMut::new();
    doc.insert("_", Item::Value(val));
    Ok(PyDocument::from_doc(doc))
}

#[pyfunction]
fn loads_unwrap(py: Python<'_>, input: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    let text = decode_toml_input(input)?;
    let doc = core::parse_document(&text).map_err(core_err_to_py)?;
    table_to_py(py, doc.as_table(), 0)
}

#[pyfunction]
#[pyo3(signature = (data, sort_keys=false))]
fn dumps(py: Python<'_>, data: &Bound<'_, PyAny>, sort_keys: bool) -> PyResult<String> {
    if let (Ok(src_doc_any), Ok(src_path_any)) = (data.getattr("_doc"), data.getattr("_path")) {
        if let (Ok(src_doc), Ok(src_path_tuple)) = (
            src_doc_any.extract::<PyRef<'_, PyDocument>>(),
            src_path_any.cast::<PyTuple>(),
        ) {
            let segs = parse_path(src_path_tuple)?;
            let guard = src_doc
                .inner
                .lock()
                .map_err(|_| PyValueError::new_err("Internal lock poisoned"))?;
            if segs.is_empty() {
                if !sort_keys {
                    return Ok(guard.to_string());
                }
                let mut cloned = guard.clone();
                drop(guard);
                core::sort_table_recursive(cloned.as_table_mut()).map_err(core_err_to_py)?;
                return Ok(cloned.to_string());
            }
            let item = core::clone_node_as_item(&guard, &segs).map_err(core_err_to_py)?;
            drop(guard);
            let mut doc = match item {
                Item::Table(t) => DocumentMut::from(t),
                Item::Value(Value::InlineTable(it)) => DocumentMut::from(it.into_table()),
                _ => {
                    return Err(CoreConvertError::new_err(
                        "dumps() requires a TOML mapping/table",
                    ))
                }
            };
            if sort_keys {
                core::sort_table_recursive(doc.as_table_mut()).map_err(core_err_to_py)?;
            }
            return Ok(doc.to_string());
        }
    }

    let mapping = data
        .cast::<PyMapping>()
        .map_err(|_| CoreConvertError::new_err("dumps() requires a mapping"))?;
    let mut doc = DocumentMut::new();
    let mut seen = HashSet::new();
    let ptr = data.as_ptr() as usize;
    seen.insert(ptr);
    for entry in mapping.items()?.iter() {
        let pair = entry.cast::<PyTuple>()?;
        let k = extract_key_str(&pair.get_item(0)?)?;
        let v = py_to_item(py, &pair.get_item(1)?, 1, &mut seen)?;
        doc.insert(&k, v);
    }
    if sort_keys {
        core::sort_table_recursive(doc.as_table_mut()).map_err(core_err_to_py)?;
    }
    Ok(doc.to_string())
}

pub fn register_module(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add("CoreParseError", m.py().get_type::<CoreParseError>())?;
    m.add("CoreConvertError", m.py().get_type::<CoreConvertError>())?;
    m.add_class::<PyDocument>()?;
    m.add_function(wrap_pyfunction!(parse, m)?)?;
    m.add_function(wrap_pyfunction!(parse_value, m)?)?;
    m.add_function(wrap_pyfunction!(loads_unwrap, m)?)?;
    m.add_function(wrap_pyfunction!(dumps, m)?)?;
    Ok(())
}
