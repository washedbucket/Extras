//! The document: loading (xref chain or recovery scan), the page tree, renumbering, pruning, compression and saving.

use crate::parser::{self, Location};
use crate::{Dictionary, Error, Object, ObjectId, Result};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write;
use std::path::Path;

/// Present when a document was decrypted. This crate does not decrypt, so it stays `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncryptionState {
    _private: (),
}

#[derive(Debug, Clone, Default)]
pub struct Document {
    pub version: String,
    pub trailer: Dictionary,
    pub objects: BTreeMap<ObjectId, Object>,
    pub max_id: u32,
    pub max_bookmark_id: u32,
    pub encryption_state: Option<EncryptionState>,
}

impl Document {
    pub fn new() -> Document {
        Document::with_version("1.4")
    }

    pub fn with_version<S: Into<String>>(version: S) -> Document {
        Document { version: version.into(), ..Document::default() }
    }

    pub fn load<P: AsRef<Path>>(path: P) -> Result<Document> {
        let data = std::fs::read(path)?;
        Document::load_mem(&data)
    }

    pub fn load_from<R: std::io::Read>(mut source: R) -> Result<Document> {
        let mut data = Vec::new();
        source.read_to_end(&mut data)?;
        Document::load_mem(&data)
    }

    pub fn load_mem(data: &[u8]) -> Result<Document> {
        let Some(start) = parser::find(&data[..data.len().min(1024)], 0, b"%PDF-") else {
            return Err(Error::Invalid("no %PDF- header".into()));
        };
        let version = {
            let rest = &data[start + 5..];
            let end = rest.iter().position(|c| !(c.is_ascii_digit() || *c == b'.')).unwrap_or(rest.len()).min(8);
            String::from_utf8_lossy(&rest[..end]).into_owned()
        };
        let mut doc = match Document::from_xref(data) {
            Ok(d) if d.trailer.has(b"Root") && !d.objects.is_empty() => d,
            _ => {
                let (objects, trailer) = parser::scan(data);
                if objects.is_empty() {
                    return Err(Error::Invalid("no objects found".into()));
                }
                let mut d = Document { trailer, objects, ..Document::default() };
                d.expand_object_streams();
                d
            }
        };
        doc.version = version;
        doc.fix_stream_lengths(data);
        doc.max_id = doc.objects.keys().map(|k| k.0).max().unwrap_or(0);
        Ok(doc)
    }

    fn from_xref(data: &[u8]) -> Result<Document> {
        let xref = parser::read_xref(data)?;
        let mut doc = Document { trailer: xref.trailer, ..Document::default() };
        let mut compressed: Vec<(u32, u32, u32)> = Vec::new();
        for (&id, &(generation, loc)) in &xref.entries {
            match loc {
                Location::Offset(off) => {
                    if let Ok((oid, object)) = parser::indirect(data, off) {
                        // Some writers get the generation in the table wrong; trust the object header.
                        let key = if oid.0 == id { oid } else { (id, generation) };
                        doc.objects.insert(key, object);
                    }
                }
                Location::Compressed(stream, index) => compressed.push((id, stream, index)),
            }
        }
        if !compressed.is_empty() {
            let mut cache: HashMap<u32, Vec<(u32, Object)>> = HashMap::new();
            for (id, stream, _) in compressed {
                let entries = cache.entry(stream).or_insert_with(|| {
                    doc.objects
                        .get(&(stream, 0))
                        .and_then(|o| o.as_stream().ok())
                        .and_then(|s| parser::object_stream(s).ok())
                        .unwrap_or_default()
                });
                if let Some((_, o)) = entries.iter().find(|(i, _)| *i == id) {
                    doc.objects.insert((id, 0), o.clone());
                }
            }
        }
        Ok(doc)
    }

    /// After a recovery scan, objects inside object streams still need unpacking.
    fn expand_object_streams(&mut self) {
        let streams: Vec<ObjectId> = self
            .objects
            .iter()
            .filter(|(_, o)| o.as_stream().is_ok_and(|s| s.dict.type_is(b"ObjStm")))
            .map(|(k, _)| *k)
            .collect();
        for sid in streams {
            let entries = self
                .objects
                .get(&sid)
                .and_then(|o| o.as_stream().ok())
                .and_then(|s| parser::object_stream(s).ok())
                .unwrap_or_default();
            for (id, o) in entries {
                self.objects.entry((id, 0)).or_insert(o);
            }
        }
    }

    /// Streams whose /Length was a reference were cut at "endstream"; re-cut them by the real length.
    fn fix_stream_lengths(&mut self, data: &[u8]) {
        let pending: Vec<(ObjectId, usize, ObjectId)> = self
            .objects
            .iter()
            .filter_map(|(id, o)| {
                let s = o.as_stream().ok()?;
                Some((*id, s.start_position?, s.dict.get(b"Length").ok()?.as_reference().ok()?))
            })
            .collect();
        for (id, start, length_id) in pending {
            let Some(len) =
                self.objects.get(&length_id).and_then(|o| o.as_i64().ok()).filter(|&l| l >= 0).map(|l| l as usize)
            else {
                continue;
            };
            if start + len > data.len() {
                continue;
            }
            if let Some(Object::Stream(s)) = self.objects.get_mut(&id) {
                s.content = data[start..start + len].to_vec();
                s.start_position = None;
                s.dict.set("Length", len as i64);
            }
        }
    }

    pub fn is_encrypted(&self) -> bool {
        self.trailer.has(b"Encrypt")
    }

    pub fn get_object(&self, id: ObjectId) -> Result<&Object> {
        self.objects.get(&id).ok_or(Error::ObjectNotFound(id))
    }

    pub fn get_object_mut(&mut self, id: ObjectId) -> Result<&mut Object> {
        self.objects.get_mut(&id).ok_or(Error::ObjectNotFound(id))
    }

    /// Follows references until a direct object.
    pub fn dereference<'a>(&'a self, object: &'a Object) -> Result<(Option<ObjectId>, &'a Object)> {
        let mut current = object;
        let mut id = None;
        for _ in 0..32 {
            match current {
                Object::Reference(r) => {
                    id = Some(*r);
                    current = self.get_object(*r)?;
                }
                _ => return Ok((id, current)),
            }
        }
        Err(Error::Invalid("a reference loop".into()))
    }

    pub fn get_dictionary(&self, id: ObjectId) -> Result<&Dictionary> {
        self.get_object(id)?.as_dict()
    }

    pub fn get_dictionary_mut(&mut self, id: ObjectId) -> Result<&mut Dictionary> {
        self.get_object_mut(id)?.as_dict_mut()
    }

    pub fn catalog(&self) -> Result<&Dictionary> {
        let root = self.trailer.get(b"Root")?;
        self.dereference(root)?.1.as_dict()
    }

    pub fn new_object_id(&mut self) -> ObjectId {
        self.max_id += 1;
        (self.max_id, 0)
    }

    pub fn add_object<T: Into<Object>>(&mut self, object: T) -> ObjectId {
        let id = self.new_object_id();
        self.objects.insert(id, object.into());
        id
    }

    pub fn set_object<T: Into<Object>>(&mut self, id: ObjectId, object: T) {
        self.objects.insert(id, object.into());
        self.max_id = self.max_id.max(id.0);
    }

    pub fn delete_object(&mut self, id: ObjectId) -> Option<Object> {
        self.objects.remove(&id)
    }

    /// Page numbers (from 1) to page object ids, in page tree order.
    pub fn get_pages(&self) -> BTreeMap<u32, ObjectId> {
        let mut out = BTreeMap::new();
        let Ok(root) = self.catalog().and_then(|c| c.get(b"Pages")).and_then(Object::as_reference) else { return out };
        let mut seen = HashSet::new();
        let mut stack = vec![root];
        let mut n = 1u32;
        // Depth-first, keeping kid order: push in reverse.
        while let Some(id) = stack.pop() {
            if !seen.insert(id) {
                continue;
            }
            let Ok(dict) = self.get_dictionary(id) else { continue };
            let is_leaf = dict.type_is(b"Page") || (!dict.has(b"Kids") && !dict.type_is(b"Pages"));
            if is_leaf {
                out.insert(n, id);
                n += 1;
                continue;
            }
            if let Ok(kids) = dict.get(b"Kids").and_then(|k| self.dereference(k)).and_then(|(_, k)| k.as_array()) {
                for kid in kids.iter().rev() {
                    if let Ok(r) = kid.as_reference() {
                        stack.push(r);
                    }
                }
            }
        }
        out
    }

    /// A page attribute that may be inherited from the page tree.
    pub(crate) fn inherited(&self, page: ObjectId, key: &[u8]) -> Option<&Object> {
        let mut id = page;
        for _ in 0..32 {
            let dict = self.get_dictionary(id).ok()?;
            if let Ok(v) = dict.get(key) {
                return self.dereference(v).ok().map(|(_, o)| o);
            }
            id = dict.get(b"Parent").ok()?.as_reference().ok()?;
        }
        None
    }

    /// The decoded content of a page (its streams joined).
    pub fn get_page_content(&self, page: ObjectId) -> Result<Vec<u8>> {
        self.page_content_limited(page, usize::MAX)
    }

    pub(crate) fn page_content_limited(&self, page: ObjectId, limit: usize) -> Result<Vec<u8>> {
        let dict = self.get_dictionary(page)?;
        let Ok(contents) = dict.get(b"Contents") else { return Ok(Vec::new()) };
        let (_, contents) = self.dereference(contents)?;
        let streams: Vec<&Object> = match contents {
            Object::Array(a) => a.iter().collect(),
            other => vec![other],
        };
        let mut out = Vec::new();
        for s in streams {
            let (_, s) = self.dereference(s)?;
            if let Ok(stream) = s.as_stream() {
                out.extend(crate::filters::decode_stream(stream, limit.saturating_sub(out.len()))?);
                out.push(b'\n');
            }
        }
        Ok(out)
    }

    pub fn get_page_contents(&self, page: ObjectId) -> Vec<ObjectId> {
        let Ok(dict) = self.get_dictionary(page) else { return Vec::new() };
        match dict.get(b"Contents") {
            Ok(Object::Reference(r)) => match self.get_object(*r) {
                Ok(Object::Array(a)) => a.iter().filter_map(|o| o.as_reference().ok()).collect(),
                _ => vec![*r],
            },
            Ok(Object::Array(a)) => a.iter().filter_map(|o| o.as_reference().ok()).collect(),
            _ => Vec::new(),
        }
    }

    /// Gives every object a new number from `start` on, keeping their order, and rewrites every reference.
    pub fn renumber_objects_with(&mut self, start: u32) {
        let map: HashMap<ObjectId, ObjectId> =
            self.objects.keys().enumerate().map(|(i, &old)| (old, (start + i as u32, 0))).collect();
        let old = std::mem::take(&mut self.objects);
        for (id, mut object) in old {
            renumber(&mut object, &map);
            self.objects.insert(map[&id], object);
        }
        let mut trailer = Object::Dictionary(std::mem::take(&mut self.trailer));
        renumber(&mut trailer, &map);
        if let Object::Dictionary(d) = trailer {
            self.trailer = d;
        }
        self.max_id = self.objects.keys().map(|k| k.0).max().unwrap_or(start.saturating_sub(1));
    }

    pub fn renumber_objects(&mut self) {
        self.renumber_objects_with(1);
    }

    /// Removes objects no reference reaches from the trailer; returns their ids.
    pub fn prune_objects(&mut self) -> Vec<ObjectId> {
        let mut reached = HashSet::new();
        let mut stack: Vec<ObjectId> = Vec::new();
        collect_refs(&Object::Dictionary(self.trailer.clone()), &mut stack);
        while let Some(id) = stack.pop() {
            if !reached.insert(id) {
                continue;
            }
            if let Some(o) = self.objects.get(&id) {
                collect_refs(o, &mut stack);
            }
        }
        let gone: Vec<ObjectId> = self.objects.keys().filter(|k| !reached.contains(k)).copied().collect();
        for id in &gone {
            self.objects.remove(id);
        }
        gone
    }

    /// Flate-encodes every unfiltered stream that shrinks.
    pub fn compress(&mut self) {
        for o in self.objects.values_mut() {
            if let Object::Stream(s) = o {
                let _ = s.compress();
            }
        }
    }

    pub fn decompress(&mut self) {
        for o in self.objects.values_mut() {
            if let Object::Stream(s) = o {
                let _ = s.decompress();
            }
        }
    }

    pub fn save<P: AsRef<Path>>(&mut self, path: P) -> std::io::Result<std::fs::File> {
        let mut file = std::fs::File::create(path)?;
        crate::writer::save(self, &mut file)?;
        file.flush()?;
        Ok(file)
    }

    pub fn save_to<W: Write>(&mut self, target: &mut W) -> std::io::Result<()> {
        crate::writer::save(self, target)
    }
}

fn renumber(o: &mut Object, map: &HashMap<ObjectId, ObjectId>) {
    match o {
        Object::Reference(r) => {
            if let Some(n) = map.get(r) {
                *r = *n;
            }
        }
        Object::Array(a) => a.iter_mut().for_each(|x| renumber(x, map)),
        Object::Dictionary(d) => d.iter_mut().for_each(|(_, v)| renumber(v, map)),
        Object::Stream(s) => s.dict.iter_mut().for_each(|(_, v)| renumber(v, map)),
        _ => {}
    }
}

fn collect_refs(o: &Object, out: &mut Vec<ObjectId>) {
    match o {
        Object::Reference(r) => out.push(*r),
        Object::Array(a) => a.iter().for_each(|x| collect_refs(x, out)),
        Object::Dictionary(d) => d.iter().for_each(|(_, v)| collect_refs(v, out)),
        Object::Stream(s) => s.dict.iter().for_each(|(_, v)| collect_refs(v, out)),
        _ => {}
    }
}
