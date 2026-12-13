use std::fmt;

use toml_edit::{Array, ArrayOfTables, DocumentMut, Formatted, InlineTable, Item, Table, Value};

pub const MAX_DEPTH: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathSegment {
    Key(String),
    Index(isize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    Table,
    InlineTable,
    Array,
    AoT,
    Value,
}

impl NodeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            NodeKind::Table => "table",
            NodeKind::InlineTable => "inline_table",
            NodeKind::Array => "array",
            NodeKind::AoT => "aot",
            NodeKind::Value => "value",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoreError {
    Parse(String),
    KeyNotFound(String),
    IndexOutOfBounds(isize),
    TypeError(String),
    AlreadyPresent(String),
    ConvertError(String),
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CoreError::Parse(msg) => write!(f, "{msg}"),
            CoreError::KeyNotFound(key) => write!(f, "Key \"{key}\" does not exist."),
            CoreError::IndexOutOfBounds(idx) => write!(f, "Index {idx} out of range"),
            CoreError::TypeError(msg) => write!(f, "{msg}"),
            CoreError::AlreadyPresent(key) => write!(f, "Key \"{key}\" already exists."),
            CoreError::ConvertError(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for CoreError {}

pub type CoreResult<T> = Result<T, CoreError>;

pub fn parse_document(text: &str) -> CoreResult<DocumentMut> {
    text.parse::<DocumentMut>()
        .map_err(|e| CoreError::Parse(e.to_string()))
}

pub fn parse_standalone_value(raw: &str) -> CoreResult<Value> {
    raw.trim()
        .parse::<Value>()
        .map_err(|e| CoreError::Parse(e.to_string()))
}

pub fn validate_comment_text(text: &str) -> CoreResult<()> {
    for ch in text.chars() {
        let code = ch as u32;
        if ch == '\n' || ch == '\r' || (code < 0x20 && ch != '\t') || code == 0x7F {
            return Err(CoreError::ConvertError(format!(
                "Invalid character {ch:?} in TOML comment"
            )));
        }
    }
    Ok(())
}

pub fn validate_trivia_text(text: &str) -> CoreResult<()> {
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let trimmed = line.trim_start_matches([' ', '\t']);
        if trimmed.is_empty() {
            continue;
        }
        if let Some(comment_body) = trimmed.strip_prefix('#') {
            validate_comment_text(comment_body)?;
        } else {
            return Err(CoreError::ConvertError(
                "Trivia may only contain whitespace and `#` comments".to_string(),
            ));
        }
    }
    Ok(())
}

pub fn resolve_index(len: usize, index: isize) -> CoreResult<usize> {
    let resolved = if index < 0 {
        let abs = index.unsigned_abs();
        if abs > len {
            return Err(CoreError::IndexOutOfBounds(index));
        }
        len - abs
    } else {
        index as usize
    };
    if resolved >= len {
        return Err(CoreError::IndexOutOfBounds(index));
    }
    Ok(resolved)
}

pub fn resolve_insert_index(len: usize, index: isize) -> usize {
    if index < 0 {
        let abs = index.unsigned_abs();
        len.saturating_sub(abs)
    } else {
        (index as usize).min(len)
    }
}

pub fn item_kind(item: &Item) -> CoreResult<NodeKind> {
    match item {
        Item::Table(_) => Ok(NodeKind::Table),
        Item::ArrayOfTables(_) => Ok(NodeKind::AoT),
        Item::Value(Value::InlineTable(_)) => Ok(NodeKind::InlineTable),
        Item::Value(Value::Array(_)) => Ok(NodeKind::Array),
        Item::Value(_) => Ok(NodeKind::Value),
        Item::None => Err(CoreError::KeyNotFound("<none>".to_string())),
    }
}

pub enum NodeRef<'a> {
    Item(&'a Item),
    Table(&'a Table),
    Value(&'a Value),
}

pub enum NodeMut<'a> {
    Item(&'a mut Item),
    Table(&'a mut Table),
    Value(&'a mut Value),
}

impl<'a> NodeRef<'a> {
    pub fn kind(&self) -> CoreResult<NodeKind> {
        match self {
            NodeRef::Item(i) => item_kind(i),
            NodeRef::Table(_) => Ok(NodeKind::Table),
            NodeRef::Value(Value::InlineTable(_)) => Ok(NodeKind::InlineTable),
            NodeRef::Value(Value::Array(_)) => Ok(NodeKind::Array),
            NodeRef::Value(_) => Ok(NodeKind::Value),
        }
    }
}

pub fn get_node<'a>(doc: &'a DocumentMut, path: &[PathSegment]) -> CoreResult<NodeRef<'a>> {
    let mut node = NodeRef::Item(doc.as_item());
    for seg in path {
        node = match (node, seg) {
            (NodeRef::Item(Item::Table(t)), PathSegment::Key(k))
            | (NodeRef::Table(t), PathSegment::Key(k)) => {
                let item = t.get(k).ok_or_else(|| CoreError::KeyNotFound(k.clone()))?;
                NodeRef::Item(item)
            }
            (NodeRef::Item(Item::Value(Value::InlineTable(t))), PathSegment::Key(k))
            | (NodeRef::Value(Value::InlineTable(t)), PathSegment::Key(k)) => {
                let val = t.get(k).ok_or_else(|| CoreError::KeyNotFound(k.clone()))?;
                NodeRef::Value(val)
            }
            (NodeRef::Item(Item::ArrayOfTables(aot)), PathSegment::Index(idx)) => {
                let pos = resolve_index(aot.len(), *idx)?;
                let tbl = aot.get(pos).ok_or(CoreError::IndexOutOfBounds(*idx))?;
                NodeRef::Table(tbl)
            }
            (NodeRef::Item(Item::Value(Value::Array(arr))), PathSegment::Index(idx))
            | (NodeRef::Value(Value::Array(arr)), PathSegment::Index(idx)) => {
                let pos = resolve_index(arr.len(), *idx)?;
                let val = arr.get(pos).ok_or(CoreError::IndexOutOfBounds(*idx))?;
                NodeRef::Value(val)
            }
            (_, PathSegment::Key(k)) => {
                return Err(CoreError::TypeError(format!(
                    "Cannot access key \"{k}\" on non-mapping node"
                )));
            }
            (_, PathSegment::Index(idx)) => {
                return Err(CoreError::TypeError(format!(
                    "Cannot access index {idx} on non-sequence node"
                )));
            }
        };
    }
    Ok(node)
}

pub fn get_node_mut<'a>(doc: &'a mut DocumentMut, path: &[PathSegment]) -> CoreResult<NodeMut<'a>> {
    let mut node = NodeMut::Item(doc.as_item_mut());
    for seg in path {
        node = match (node, seg) {
            (NodeMut::Item(Item::Table(t)), PathSegment::Key(k))
            | (NodeMut::Table(t), PathSegment::Key(k)) => {
                let item = t
                    .get_mut(k)
                    .ok_or_else(|| CoreError::KeyNotFound(k.clone()))?;
                NodeMut::Item(item)
            }
            (NodeMut::Item(Item::Value(Value::InlineTable(t))), PathSegment::Key(k))
            | (NodeMut::Value(Value::InlineTable(t)), PathSegment::Key(k)) => {
                let val = t
                    .get_mut(k)
                    .ok_or_else(|| CoreError::KeyNotFound(k.clone()))?;
                NodeMut::Value(val)
            }
            (NodeMut::Item(Item::ArrayOfTables(aot)), PathSegment::Index(idx)) => {
                let pos = resolve_index(aot.len(), *idx)?;
                let tbl = aot.get_mut(pos).ok_or(CoreError::IndexOutOfBounds(*idx))?;
                NodeMut::Table(tbl)
            }
            (NodeMut::Item(Item::Value(Value::Array(arr))), PathSegment::Index(idx))
            | (NodeMut::Value(Value::Array(arr)), PathSegment::Index(idx)) => {
                let pos = resolve_index(arr.len(), *idx)?;
                let val = arr.get_mut(pos).ok_or(CoreError::IndexOutOfBounds(*idx))?;
                NodeMut::Value(val)
            }
            (_, PathSegment::Key(k)) => {
                return Err(CoreError::TypeError(format!(
                    "Cannot mutate key \"{k}\" on non-mapping node"
                )));
            }
            (_, PathSegment::Index(idx)) => {
                return Err(CoreError::TypeError(format!(
                    "Cannot mutate index {idx} on non-sequence node"
                )));
            }
        };
    }
    Ok(node)
}

pub fn node_keys(doc: &DocumentMut, path: &[PathSegment]) -> CoreResult<Vec<String>> {
    match get_node(doc, path)? {
        NodeRef::Item(Item::Table(t)) | NodeRef::Table(t) => {
            Ok(t.iter().map(|(k, _)| k.to_string()).collect())
        }
        NodeRef::Item(Item::Value(Value::InlineTable(t)))
        | NodeRef::Value(Value::InlineTable(t)) => {
            Ok(t.iter().map(|(k, _)| k.to_string()).collect())
        }
        _ => Err(CoreError::TypeError(
            "keys() is only supported on tables".to_string(),
        )),
    }
}

pub fn node_len(doc: &DocumentMut, path: &[PathSegment]) -> CoreResult<usize> {
    match get_node(doc, path)? {
        NodeRef::Item(Item::Table(t)) | NodeRef::Table(t) => Ok(t.len()),
        NodeRef::Item(Item::Value(Value::InlineTable(t)))
        | NodeRef::Value(Value::InlineTable(t)) => Ok(t.len()),
        NodeRef::Item(Item::Value(Value::Array(a))) | NodeRef::Value(Value::Array(a)) => {
            Ok(a.len())
        }
        NodeRef::Item(Item::ArrayOfTables(aot)) => Ok(aot.len()),
        NodeRef::Item(Item::Value(Value::String(s))) | NodeRef::Value(Value::String(s)) => {
            Ok(s.value().chars().count())
        }
        _ => Err(CoreError::TypeError("Object has no len()".to_string())),
    }
}

pub fn node_contains_key(doc: &DocumentMut, path: &[PathSegment], key: &str) -> CoreResult<bool> {
    match get_node(doc, path)? {
        NodeRef::Item(Item::Table(t)) | NodeRef::Table(t) => Ok(t.contains_key(key)),
        NodeRef::Item(Item::Value(Value::InlineTable(t)))
        | NodeRef::Value(Value::InlineTable(t)) => Ok(t.contains_key(key)),
        _ => Ok(false),
    }
}

pub fn node_as_string(doc: &DocumentMut, path: &[PathSegment]) -> CoreResult<String> {
    if path.is_empty() {
        return Ok(doc.to_string());
    }
    match get_node(doc, path)? {
        NodeRef::Item(i) => Ok(i.to_string()),
        NodeRef::Table(t) => Ok(t.to_string()),
        NodeRef::Value(v) => Ok(v.to_string()),
    }
}

pub fn clone_node_as_item(doc: &DocumentMut, path: &[PathSegment]) -> CoreResult<Item> {
    match get_node(doc, path)? {
        NodeRef::Item(i) => Ok(i.clone()),
        NodeRef::Table(t) => Ok(Item::Table(t.clone())),
        NodeRef::Value(v) => Ok(Item::Value(v.clone())),
    }
}

fn item_into_value(item: Item) -> CoreResult<Value> {
    match item {
        Item::Value(v) => Ok(v),
        Item::Table(t) => Ok(Value::InlineTable(t.into_inline_table())),
        Item::ArrayOfTables(aot) => {
            let mut arr = Array::new();
            for t in aot.into_iter() {
                arr.push(Value::InlineTable(t.into_inline_table()));
            }
            Ok(Value::Array(arr))
        }
        Item::None => Err(CoreError::ConvertError(
            "Cannot convert empty item into TOML value".to_string(),
        )),
    }
}

fn item_into_table(item: Item) -> CoreResult<Table> {
    match item {
        Item::Table(t) => Ok(t),
        Item::Value(Value::InlineTable(it)) => Ok(it.into_table()),
        _ => Err(CoreError::TypeError(
            "Array of tables elements must be tables".to_string(),
        )),
    }
}

fn merge_decor(old: &toml_edit::Decor, new: &mut toml_edit::Decor) {
    let new_prefix_empty = new
        .prefix()
        .and_then(|s| s.as_str())
        .is_none_or(str::is_empty);
    let new_suffix_empty = new
        .suffix()
        .and_then(|s| s.as_str())
        .is_none_or(str::is_empty);
    if new_prefix_empty {
        if let Some(old_prefix) = old.prefix().and_then(|s| s.as_str()) {
            new.set_prefix(old_prefix);
        }
    }
    if new_suffix_empty {
        if let Some(old_suffix) = old.suffix().and_then(|s| s.as_str()) {
            new.set_suffix(old_suffix);
        }
    }
}

/// Set a key on a Table or InlineTable while preserving existing key/value decor (inline comments
/// and whitespace) when replacing an existing value, unless the replacement already carries its
/// own explicit prefix/suffix decor.
pub fn set_key(
    doc: &mut DocumentMut,
    path: &[PathSegment],
    key: &str,
    mut new_item: Item,
) -> CoreResult<()> {
    match get_node_mut(doc, path)? {
        NodeMut::Item(Item::Table(t)) | NodeMut::Table(t) => {
            if let Some(existing) = t.get_mut(key) {
                if let (Item::Value(old_v), Item::Value(new_v)) = (&*existing, &mut new_item) {
                    merge_decor(old_v.decor(), new_v.decor_mut());
                } else if let (Item::Table(old_t), Item::Table(new_t)) = (&*existing, &mut new_item)
                {
                    merge_decor(old_t.decor(), new_t.decor_mut());
                }
                *existing = new_item;
            } else {
                t.insert(key, new_item);
            }
            Ok(())
        }
        NodeMut::Item(Item::Value(Value::InlineTable(t)))
        | NodeMut::Value(Value::InlineTable(t)) => {
            let mut new_val = item_into_value(new_item)?;
            if let Some(existing) = t.get_mut(key) {
                merge_decor(existing.decor(), new_val.decor_mut());
                *existing = new_val;
            } else {
                t.insert(key, new_val);
            }
            Ok(())
        }
        _ => Err(CoreError::TypeError(
            "Key assignment is only supported on tables".to_string(),
        )),
    }
}

pub fn del_key(doc: &mut DocumentMut, path: &[PathSegment], key: &str) -> CoreResult<()> {
    match get_node_mut(doc, path)? {
        NodeMut::Item(Item::Table(t)) | NodeMut::Table(t) => {
            if t.remove(key).is_none() {
                return Err(CoreError::KeyNotFound(key.to_string()));
            }
            Ok(())
        }
        NodeMut::Item(Item::Value(Value::InlineTable(t)))
        | NodeMut::Value(Value::InlineTable(t)) => {
            if t.remove(key).is_none() {
                return Err(CoreError::KeyNotFound(key.to_string()));
            }
            Ok(())
        }
        _ => Err(CoreError::TypeError(
            "Key deletion is only supported on tables".to_string(),
        )),
    }
}

pub fn clear_node(doc: &mut DocumentMut, path: &[PathSegment]) -> CoreResult<()> {
    match get_node_mut(doc, path)? {
        NodeMut::Item(Item::Table(t)) | NodeMut::Table(t) => {
            t.clear();
            Ok(())
        }
        NodeMut::Item(Item::Value(Value::InlineTable(t)))
        | NodeMut::Value(Value::InlineTable(t)) => {
            t.clear();
            Ok(())
        }
        NodeMut::Item(Item::Value(Value::Array(a))) | NodeMut::Value(Value::Array(a)) => {
            a.clear();
            Ok(())
        }
        NodeMut::Item(Item::ArrayOfTables(aot)) => {
            aot.clear();
            Ok(())
        }
        _ => Err(CoreError::TypeError(
            "clear() is only supported on tables and arrays".to_string(),
        )),
    }
}

pub fn seq_push(doc: &mut DocumentMut, path: &[PathSegment], item: Item) -> CoreResult<()> {
    match get_node_mut(doc, path)? {
        NodeMut::Item(Item::Value(Value::Array(a))) | NodeMut::Value(Value::Array(a)) => {
            let val = item_into_value(item)?;
            a.push_formatted(val);
            Ok(())
        }
        NodeMut::Item(Item::ArrayOfTables(aot)) => {
            let tbl = item_into_table(item)?;
            aot.push(tbl);
            Ok(())
        }
        _ => Err(CoreError::TypeError(
            "append() is only supported on arrays and arrays of tables".to_string(),
        )),
    }
}

pub fn seq_insert(
    doc: &mut DocumentMut,
    path: &[PathSegment],
    index: isize,
    item: Item,
) -> CoreResult<()> {
    match get_node_mut(doc, path)? {
        NodeMut::Item(Item::Value(Value::Array(a))) | NodeMut::Value(Value::Array(a)) => {
            let pos = resolve_insert_index(a.len(), index);
            let val = item_into_value(item)?;
            a.insert_formatted(pos, val);
            Ok(())
        }
        NodeMut::Item(Item::ArrayOfTables(aot)) => {
            let pos = resolve_insert_index(aot.len(), index);
            let tbl = item_into_table(item)?;
            let mut tables: Vec<Table> = aot.iter().cloned().collect();
            tables.insert(pos, tbl);
            aot.clear();
            for t in tables {
                aot.push(t);
            }
            Ok(())
        }
        _ => Err(CoreError::TypeError(
            "insert() is only supported on arrays and arrays of tables".to_string(),
        )),
    }
}

pub fn seq_set(
    doc: &mut DocumentMut,
    path: &[PathSegment],
    index: isize,
    item: Item,
) -> CoreResult<()> {
    match get_node_mut(doc, path)? {
        NodeMut::Item(Item::Value(Value::Array(a))) | NodeMut::Value(Value::Array(a)) => {
            let pos = resolve_index(a.len(), index)?;
            let mut val = item_into_value(item)?;
            if let Some(old) = a.get(pos) {
                merge_decor(old.decor(), val.decor_mut());
            }
            a.replace_formatted(pos, val);
            Ok(())
        }
        NodeMut::Item(Item::ArrayOfTables(aot)) => {
            let pos = resolve_index(aot.len(), index)?;
            let tbl = item_into_table(item)?;
            if let Some(slot) = aot.get_mut(pos) {
                *slot = tbl;
            }
            Ok(())
        }
        _ => Err(CoreError::TypeError(
            "Index assignment is only supported on arrays and arrays of tables".to_string(),
        )),
    }
}

/// Atomic slice assignment: all replacement items are already validated & converted before
/// mutating the target sequence, preventing self-slice aliasing and partial mutation.
pub fn seq_set_slice(
    doc: &mut DocumentMut,
    path: &[PathSegment],
    indices: &[usize],
    insert_at: usize,
    extended: bool,
    items: Vec<Item>,
) -> CoreResult<()> {
    if extended && items.len() != indices.len() {
        return Err(CoreError::TypeError(format!(
            "attempt to assign sequence of size {} to extended slice of size {}",
            items.len(),
            indices.len()
        )));
    }
    match get_node_mut(doc, path)? {
        NodeMut::Item(Item::Value(Value::Array(a))) | NodeMut::Value(Value::Array(a)) => {
            // Convert all items up front so no partial mutation occurs on error.
            let vals: Vec<Value> = items
                .into_iter()
                .map(item_into_value)
                .collect::<CoreResult<_>>()?;
            if extended {
                for (&idx, mut val) in indices.iter().zip(vals) {
                    if let Some(old) = a.get(idx) {
                        merge_decor(old.decor(), val.decor_mut());
                    }
                    a.replace_formatted(idx, val);
                }
            } else {
                let mut sorted_desc = indices.to_vec();
                sorted_desc.sort_unstable_by(|x, y| y.cmp(x));
                for idx in sorted_desc {
                    a.remove(idx);
                }
                let base = insert_at.min(a.len());
                for (offset, val) in vals.into_iter().enumerate() {
                    a.insert_formatted(base + offset, val);
                }
            }
            Ok(())
        }
        NodeMut::Item(Item::ArrayOfTables(aot)) => {
            let new_tables: Vec<Table> = items
                .into_iter()
                .map(item_into_table)
                .collect::<CoreResult<_>>()?;
            let mut tables: Vec<Table> = aot.iter().cloned().collect();
            if extended {
                for (&idx, tbl) in indices.iter().zip(new_tables) {
                    if idx < tables.len() {
                        tables[idx] = tbl;
                    }
                }
            } else {
                let mut sorted_desc = indices.to_vec();
                sorted_desc.sort_unstable_by(|x, y| y.cmp(x));
                for idx in sorted_desc {
                    if idx < tables.len() {
                        tables.remove(idx);
                    }
                }
                let base = insert_at.min(tables.len());
                for (offset, tbl) in new_tables.into_iter().enumerate() {
                    tables.insert(base + offset, tbl);
                }
            }
            aot.clear();
            for t in tables {
                aot.push(t);
            }
            Ok(())
        }
        _ => Err(CoreError::TypeError(
            "Slice assignment is only supported on arrays and arrays of tables".to_string(),
        )),
    }
}

pub fn seq_del(doc: &mut DocumentMut, path: &[PathSegment], index: isize) -> CoreResult<()> {
    match get_node_mut(doc, path)? {
        NodeMut::Item(Item::Value(Value::Array(a))) | NodeMut::Value(Value::Array(a)) => {
            let pos = resolve_index(a.len(), index)?;
            a.remove(pos);
            Ok(())
        }
        NodeMut::Item(Item::ArrayOfTables(aot)) => {
            let pos = resolve_index(aot.len(), index)?;
            aot.remove(pos);
            Ok(())
        }
        _ => Err(CoreError::TypeError(
            "Index deletion is only supported on arrays and arrays of tables".to_string(),
        )),
    }
}

pub fn array_set_multiline(
    doc: &mut DocumentMut,
    path: &[PathSegment],
    multiline: bool,
) -> CoreResult<()> {
    match get_node_mut(doc, path)? {
        NodeMut::Item(Item::Value(Value::Array(a))) | NodeMut::Value(Value::Array(a)) => {
            if multiline {
                for item in a.iter_mut() {
                    item.decor_mut().set_prefix("\n    ");
                }
                a.set_trailing("\n");
                a.set_trailing_comma(true);
            } else {
                for (i, item) in a.iter_mut().enumerate() {
                    item.decor_mut().set_prefix(if i == 0 { "" } else { " " });
                    item.decor_mut().set_suffix("");
                }
                a.set_trailing("");
                a.set_trailing_comma(false);
            }
            Ok(())
        }
        _ => Err(CoreError::TypeError(
            "multiline() is only supported on arrays".to_string(),
        )),
    }
}

pub fn add_trivia(doc: &mut DocumentMut, path: &[PathSegment], text: &str) -> CoreResult<()> {
    validate_trivia_text(text)?;
    if path.is_empty() {
        if doc.as_table().is_empty() {
            let decor = doc.as_table_mut().decor_mut();
            let existing = decor.prefix().and_then(|s| s.as_str()).unwrap_or("");
            let mut next = existing.to_string();
            next.push_str(text);
            decor.set_prefix(next);
        } else {
            let mut cur = doc.trailing().as_str().unwrap_or("").to_string();
            cur.push_str(text);
            doc.set_trailing(cur);
        }
        return Ok(());
    }
    match get_node_mut(doc, path)? {
        NodeMut::Item(Item::Table(t)) | NodeMut::Table(t) => {
            let decor = t.decor_mut();
            let existing = decor.suffix().and_then(|s| s.as_str()).unwrap_or("");
            let mut next = existing.to_string();
            next.push_str(text);
            decor.set_suffix(next);
            Ok(())
        }
        NodeMut::Item(Item::Value(Value::Array(a))) | NodeMut::Value(Value::Array(a)) => {
            let mut next = a.trailing().as_str().unwrap_or("").to_string();
            next.push_str(text);
            a.set_trailing(next);
            Ok(())
        }
        _ => Err(CoreError::TypeError(
            "Trivia can only be added to documents, tables, or arrays".to_string(),
        )),
    }
}

pub fn set_inline_comment(
    doc: &mut DocumentMut,
    path: &[PathSegment],
    comment: &str,
) -> CoreResult<()> {
    validate_comment_text(comment)?;
    let suffix = format!(" # {comment}");
    match get_node_mut(doc, path)? {
        NodeMut::Item(Item::Value(v)) | NodeMut::Value(v) => {
            v.decor_mut().set_suffix(suffix);
            Ok(())
        }
        NodeMut::Item(Item::Table(t)) | NodeMut::Table(t) => {
            t.decor_mut().set_suffix(suffix);
            Ok(())
        }
        _ => Err(CoreError::TypeError(
            "Cannot attach inline comment to this node".to_string(),
        )),
    }
}

pub fn set_super_table(
    doc: &mut DocumentMut,
    path: &[PathSegment],
    is_super: bool,
) -> CoreResult<()> {
    match get_node_mut(doc, path)? {
        NodeMut::Item(Item::Table(t)) | NodeMut::Table(t) => {
            t.set_implicit(is_super);
            Ok(())
        }
        _ => Err(CoreError::TypeError(
            "super_table is only supported on tables".to_string(),
        )),
    }
}

pub fn is_super_table(doc: &DocumentMut, path: &[PathSegment]) -> CoreResult<bool> {
    match get_node(doc, path)? {
        NodeRef::Item(Item::Table(t)) | NodeRef::Table(t) => Ok(t.is_implicit()),
        _ => Ok(false),
    }
}

pub fn sort_table_recursive(table: &mut Table) -> CoreResult<()> {
    sort_table_inner(table, 0)
}

fn sort_table_inner(table: &mut Table, depth: usize) -> CoreResult<()> {
    if depth > MAX_DEPTH {
        return Err(CoreError::ConvertError(format!(
            "Maximum nesting depth ({MAX_DEPTH}) exceeded"
        )));
    }
    table.sort_values();
    let mut pos: isize = 0;
    for (_, item) in table.iter_mut() {
        match item {
            Item::Table(t) => {
                t.set_position(Some(pos));
                pos += 1;
                sort_table_inner(t, depth + 1)?;
            }
            Item::ArrayOfTables(aot) => {
                for t in aot.iter_mut() {
                    t.set_position(Some(pos));
                    pos += 1;
                    sort_table_inner(t, depth + 1)?;
                }
            }
            Item::Value(v) => {
                sort_value_inner(v, depth + 1)?;
            }
            Item::None => {}
        }
    }
    Ok(())
}

fn sort_inline_table_inner(table: &mut InlineTable, depth: usize) -> CoreResult<()> {
    if depth > MAX_DEPTH {
        return Err(CoreError::ConvertError(format!(
            "Maximum nesting depth ({MAX_DEPTH}) exceeded"
        )));
    }
    table.sort_values();
    for (_, val) in table.iter_mut() {
        sort_value_inner(val, depth + 1)?;
    }
    Ok(())
}

fn sort_value_inner(val: &mut Value, depth: usize) -> CoreResult<()> {
    if depth > MAX_DEPTH {
        return Err(CoreError::ConvertError(format!(
            "Maximum nesting depth ({MAX_DEPTH}) exceeded"
        )));
    }
    match val {
        Value::InlineTable(it) => sort_inline_table_inner(it, depth + 1)?,
        Value::Array(arr) => {
            for elem in arr.iter_mut() {
                sort_value_inner(elem, depth + 1)?;
            }
        }
        _ => {}
    }
    Ok(())
}

pub fn new_table_doc(is_super: bool) -> DocumentMut {
    let mut doc = DocumentMut::new();
    doc.as_table_mut().set_implicit(is_super);
    doc
}

pub fn new_inline_table_doc() -> DocumentMut {
    let mut doc = DocumentMut::new();
    let it = InlineTable::new();
    doc.insert("_", Item::Value(Value::InlineTable(it)));
    doc
}

pub fn new_array_doc() -> DocumentMut {
    let mut doc = DocumentMut::new();
    let arr = Array::new();
    doc.insert("_", Item::Value(Value::Array(arr)));
    doc
}

pub fn new_aot_doc() -> DocumentMut {
    let mut doc = DocumentMut::new();
    let aot = ArrayOfTables::new();
    doc.insert("_", Item::ArrayOfTables(aot));
    doc
}

pub fn make_formatted_string(s: &str, literal: bool, multiline: bool) -> Value {
    let candidate = if literal {
        if multiline {
            // TOML trims the first newline immediately following opening `'''`.
            if s.starts_with('\n') || s.starts_with("\r\n") {
                format!("'''\n{s}'''")
            } else {
                format!("'''{s}'''")
            }
        } else {
            format!("'{s}'")
        }
    } else if multiline {
        let escaped = s.replace('\\', "\\\\").replace("\"\"\"", "\\\"\\\"\\\"");
        if s.starts_with('\n') || s.starts_with("\r\n") {
            format!("\"\"\"\n{escaped}\"\"\"")
        } else {
            format!("\"\"\"{escaped}\"\"\"")
        }
    } else {
        return Value::String(Formatted::new(s.to_string()));
    };

    if let Ok(Value::String(parsed)) = candidate.parse::<Value>() {
        if parsed.value() == s {
            return Value::String(parsed);
        }
    }
    Value::String(Formatted::new(s.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_preserves_comments_whitespace_and_order() {
        let src = "# Top comment\n\n[tool.poetry]\nname = \"demo\" # package name\nversion = \"0.1.0\" # keep me\n";
        let mut doc = parse_document(src).unwrap();
        set_key(
            &mut doc,
            &[
                PathSegment::Key("tool".into()),
                PathSegment::Key("poetry".into()),
            ],
            "version",
            Item::Value(Value::from("0.2.0")),
        )
        .unwrap();
        let out = doc.to_string();
        assert_eq!(
            out,
            "# Top comment\n\n[tool.poetry]\nname = \"demo\" # package name\nversion = \"0.2.0\" # keep me\n"
        );
    }

    #[test]
    fn negative_indexing_on_arrays_and_aots() {
        let mut doc =
            parse_document("nums = [10, 20, 30]\n\n[[items]]\na = 1\n\n[[items]]\na = 2\n")
                .unwrap();
        seq_set(
            &mut doc,
            &[PathSegment::Key("nums".into())],
            -1,
            Item::Value(Value::from(99)),
        )
        .unwrap();
        assert_eq!(
            node_as_string(
                &doc,
                &[PathSegment::Key("nums".into()), PathSegment::Index(-1)]
            )
            .unwrap()
            .trim(),
            "99"
        );
        set_key(
            &mut doc,
            &[PathSegment::Key("items".into()), PathSegment::Index(-1)],
            "a",
            Item::Value(Value::from(42)),
        )
        .unwrap();
        assert_eq!(
            node_as_string(
                &doc,
                &[
                    PathSegment::Key("items".into()),
                    PathSegment::Index(1),
                    PathSegment::Key("a".into()),
                ]
            )
            .unwrap()
            .trim(),
            "42"
        );
    }

    #[test]
    fn sort_keys_sorts_subtables_and_nested_keys() {
        let mut doc = parse_document("b = 1\na = 2\n[z]\ny = 1\nx = 2\n[c]\nq = 1\n").unwrap();
        sort_table_recursive(doc.as_table_mut()).unwrap();
        let rendered = doc.to_string();
        let c_pos = rendered.find("[c]").unwrap();
        let z_pos = rendered.find("[z]").unwrap();
        assert!(c_pos < z_pos, "expected [c] before [z], got:\n{rendered}");
    }

    #[test]
    fn multiline_string_preserves_leading_newline() {
        for (literal, multiline) in [(false, true), (true, true)] {
            let v = make_formatted_string("\nhello", literal, multiline);
            assert_eq!(v.as_str(), Some("\nhello"));
        }
    }

    #[test]
    fn comment_injection_with_newline_is_rejected() {
        let mut doc = parse_document("a = 1\n").unwrap();
        let err = set_inline_comment(&mut doc, &[PathSegment::Key("a".into())], "ok\nevil = true")
            .unwrap_err();
        assert!(matches!(err, CoreError::ConvertError(_)));
    }

    #[test]
    fn leading_trivia_stays_before_keys() {
        let mut doc = DocumentMut::new();
        add_trivia(&mut doc, &[], "# Header\n\n").unwrap();
        set_key(&mut doc, &[], "a", Item::Value(Value::from(1))).unwrap();
        assert_eq!(doc.to_string(), "# Header\n\na = 1\n");
    }

    #[test]
    fn parse_error_returns_core_parse_error() {
        let err = parse_document("a = [1, 2").unwrap_err();
        assert!(matches!(err, CoreError::Parse(_)));
    }
}
