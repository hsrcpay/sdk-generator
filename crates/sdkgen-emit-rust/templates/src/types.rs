{{ header }}
//! Types shared by every resource.

use serde::{Deserialize, Serialize};

/// Your key-value data on an object.
pub type Metadata = serde_json::Map<String, serde_json::Value>;

/// One page of a list endpoint. Use [`Call::paginate`](crate::Call::paginate) to walk every page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Page<T> {
    /// The items of this page.
    #[serde(rename = {{ page_items | tojson }})]
    pub data: Vec<T>,
{% for f in page_fields %}
    /// `{{ f }}` of the page envelope.
    #[serde(default)]
    pub {{ f }}: u64,
{% endfor %}
}

impl<T> Page<T> {
    /// Whether a page follows this one.
    pub fn has_next(&self) -> bool {
        self.page < self.pages
    }
}
{{ shared_types }}
