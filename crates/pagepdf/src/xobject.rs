//! Images placed on pages.

use crate::{Dictionary, Document, Object, ObjectId, Result};

/// One image XObject as stored: its size, colour space, filters and still-encoded bytes.
#[derive(Debug, Clone)]
pub struct PdfImage<'a> {
    pub id: ObjectId,
    pub width: i64,
    pub height: i64,
    pub color_space: Option<String>,
    pub filters: Option<Vec<String>>,
    pub bits_per_component: Option<i64>,
    pub content: &'a [u8],
    pub origin_dict: &'a Dictionary,
}

impl Document {
    /// The image XObjects in a page's resources (not inline images, not images inside form XObjects).
    pub fn get_page_images(&self, page: ObjectId) -> Result<Vec<PdfImage<'_>>> {
        let mut out = Vec::new();
        let Some(resources) = self.inherited(page, b"Resources").and_then(|r| r.as_dict().ok()) else { return Ok(out) };
        let Ok(xobjects) = resources.get(b"XObject").and_then(|x| self.dereference(x)).and_then(|(_, x)| x.as_dict())
        else {
            return Ok(out);
        };
        for (_, value) in xobjects.iter() {
            let Ok(id) = value.as_reference() else { continue };
            let Ok(Object::Stream(stream)) = self.get_object(id) else { continue };
            let dict = &stream.dict;
            if dict.get(b"Subtype").and_then(Object::as_name).ok() != Some(b"Image") {
                continue;
            }
            let number =
                |k: &[u8]| dict.get(k).ok().and_then(|v| self.dereference(v).ok()).and_then(|(_, v)| v.as_i64().ok());
            let color_space =
                dict.get(b"ColorSpace").ok().and_then(|v| self.dereference(v).ok()).and_then(|(_, v)| match v {
                    Object::Name(n) => Some(String::from_utf8_lossy(n).into_owned()),
                    Object::Array(a) => {
                        a.first().and_then(|n| n.as_name().ok()).map(|n| String::from_utf8_lossy(n).into_owned())
                    }
                    _ => None,
                });
            let filters = stream
                .filters()
                .ok()
                .map(|f| f.iter().map(|n| String::from_utf8_lossy(n).into_owned()).collect::<Vec<_>>())
                .filter(|f| !f.is_empty());
            out.push(PdfImage {
                id,
                width: number(b"Width").unwrap_or(0),
                height: number(b"Height").unwrap_or(0),
                color_space,
                filters,
                bits_per_component: number(b"BitsPerComponent"),
                content: &stream.content,
                origin_dict: dict,
            });
        }
        Ok(out)
    }
}
