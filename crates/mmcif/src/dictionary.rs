//! What the PDBx/mmCIF dictionary says about categories and items.

use std::collections::HashMap;
use std::io::Read;
use std::sync::LazyLock;

use flate2::read::GzDecoder;

/// Where a name is documented if no bundled dictionary has it.
const BASE_URL: &str = "https://mmcif.wwpdb.org/dictionaries/mmcif_pdbx_v50.dic";

/// The bundled dictionary: PDBx/mmCIF v5, IHMCIF, flrCIF, 3DEM and ModelCIF as
/// one.
///
/// Upper and lower case are the same in all names that you give.
#[derive(Debug)]
pub struct Dictionary {
    // The keys are in lower case. The key of an item is "_category.item".
    types: HashMap<Vec<u8>, ItemType>,
    items: HashMap<Vec<u8>, Vec<&'static str>>,
    documentation: HashMap<Vec<u8>, Documentation>,
    categories: HashMap<Vec<u8>, CategoryInfo>,
    relationships: Vec<Relationship>,
}

/// The type of the values of an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemType {
    /// Text. Also the type of ranges, lists and unknown items.
    Text,
    /// Whole numbers.
    Integer,
    /// Numbers with a decimal point.
    Float,
}

/// What the dictionary says about a category. A field is `None` if the
/// dictionary does not have it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct CategoryInfo {
    /// What the category is for.
    pub description: Option<String>,
    /// The category groups that it is in.
    pub groups: Vec<String>,
    /// Whether each data block must have the category.
    pub is_mandatory: Option<bool>,
    /// Whether the category can have only one row in a data block.
    pub is_single_row: Option<bool>,
}

/// A link between two items: the values of the child item refer to values of
/// the parent item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Relationship {
    /// The category of the parent item.
    pub parent_category: &'static str,
    /// The parent item, without its category.
    pub parent_item: &'static str,
    /// The category of the child item.
    pub child_category: &'static str,
    /// The child item, without its category.
    pub child_item: &'static str,
}

/// Where a name is documented, and how the dictionary writes that name.
#[derive(Debug)]
struct Documentation {
    name: &'static str,
    url: &'static str,
}

impl Dictionary {
    /// The dictionary. The first call reads it, and later calls are free.
    pub fn get() -> &'static Self {
        static DICTIONARY: LazyLock<Dictionary> = LazyLock::new(Dictionary::load);
        &DICTIONARY
    }

    /// The type of an item. An unknown item is [`ItemType::Text`].
    pub fn item_type(&self, category: impl AsRef<[u8]>, item: impl AsRef<[u8]>) -> ItemType {
        let key = item_name(category.as_ref(), item.as_ref()).to_ascii_lowercase();
        self.types.get(&key).copied().unwrap_or(ItemType::Text)
    }

    /// All items of a category. `None` if the category is unknown.
    pub fn items(&self, category: impl AsRef<[u8]>) -> Option<&[&'static str]> {
        let key = category.as_ref().to_ascii_lowercase();
        self.items.get(&key).map(Vec::as_slice)
    }

    /// What the dictionary says about a category. `None` if it is unknown.
    pub fn category(&self, category: impl AsRef<[u8]>) -> Option<&CategoryInfo> {
        self.categories.get(&category.as_ref().to_ascii_lowercase())
    }

    /// The web page of a category, in the dictionary that defines it.
    pub fn category_url(&self, category: impl AsRef<[u8]>) -> String {
        self.url("Categories", category.as_ref())
    }

    /// The web page of an item, in the dictionary that defines it.
    pub fn item_url(&self, category: impl AsRef<[u8]>, item: impl AsRef<[u8]>) -> String {
        self.url("Items", &item_name(category.as_ref(), item.as_ref()))
    }

    /// All links between items.
    pub fn relationships(&self) -> &[Relationship] {
        &self.relationships
    }

    fn url(&self, section: &str, name: &[u8]) -> String {
        match self.documentation.get(&name.to_ascii_lowercase()) {
            Some(Documentation { name, url }) => format!("{url}/{section}/{name}.html"),
            None => {
                let name = String::from_utf8_lossy(name);
                format!("{BASE_URL}/{section}/{name}.html")
            }
        }
    }

    fn load() -> Self {
        let mut types = HashMap::new();
        let mut items: HashMap<_, Vec<_>> = HashMap::new();
        for [name, item_type] in rows(include_bytes!("../dict/mmcif_type_index.tsv.gz")) {
            let item_type = match item_type {
                "DOUBLE" => ItemType::Float,
                "BIGINT" => ItemType::Integer,
                _ => ItemType::Text,
            };
            types.insert(key(name), item_type);
            let (category, item) = split_item(name);
            items.entry(key(category)).or_default().push(item);
        }

        let documentation = rows(include_bytes!("../dict/mmcif_documentation.tsv.gz"))
            .map(|[name, url]| (key(name), Documentation { name, url }))
            .collect();

        let relationships = rows(include_bytes!("../dict/mmcif_relationships.tsv.gz"))
            .map(|[parent, child]| {
                let (parent_category, parent_item) = split_item(parent);
                let (child_category, child_item) = split_item(child);
                Relationship {
                    parent_category,
                    parent_item,
                    child_category,
                    child_item,
                }
            })
            .collect();

        let mut categories: HashMap<_, CategoryInfo> = HashMap::new();
        for [name, field, value] in rows(include_bytes!("../dict/mmcif_categories.tsv.gz")) {
            let info = categories.entry(key(name)).or_default();
            match field {
                "description" => info.description = Some(unescape(value)),
                "group" => info.groups.push(unescape(value)),
                "is_mandatory" => info.is_mandatory = Some(value == "true"),
                "is_single_row" => info.is_single_row = Some(value == "true"),
                _ => {} // the other fields are for the generator
            }
        }

        Self {
            types,
            items,
            documentation,
            categories,
            relationships,
        }
    }
}

fn key(name: &str) -> Vec<u8> {
    name.to_ascii_lowercase().into_bytes()
}

fn item_name(category: &[u8], item: &[u8]) -> Vec<u8> {
    [b"_", category, b".", item].concat()
}

/// Splits "_category.item".
fn split_item(name: &'static str) -> (&'static str, &'static str) {
    name.strip_prefix('_')
        .and_then(|name| name.split_once('.'))
        .expect("the bundled item names have a category")
}

/// The rows of a bundled TSV file, without its comments.
fn rows<const N: usize>(gzip: &[u8]) -> impl Iterator<Item = [&'static str; N]> {
    let mut text = String::new();
    GzDecoder::new(gzip)
        .read_to_string(&mut text)
        .expect("the bundled dictionary is valid");
    // The dictionary lives as long as the program, so its names can too.
    let text: &'static str = text.leak();
    text.lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| {
            let fields: Vec<_> = line.split('\t').collect();
            fields.try_into().expect("each row has all its fields")
        })
}

fn unescape(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(char) = chars.next() {
        result.push(match char {
            '\\' => match chars.next() {
                Some('n') => '\n',
                Some('r') => '\r',
                Some('t') => '\t',
                other => other.unwrap_or('\\'),
            },
            char => char,
        });
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gives_the_type_of_an_item() {
        let dictionary = Dictionary::get();
        assert_eq!(
            dictionary.item_type("atom_site", "Cartn_x"),
            ItemType::Float
        );
        assert_eq!(
            dictionary.item_type("ATOM_SITE", "cartn_X"),
            ItemType::Float
        );
        assert_eq!(
            dictionary.item_type("atom_site", "label_seq_id"),
            ItemType::Integer
        );
        assert_eq!(
            dictionary.item_type("atom_site", "type_symbol"),
            ItemType::Text
        );
        assert_eq!(dictionary.item_type("atom_site", "nope"), ItemType::Text);
        assert_eq!(dictionary.item_type(b"\xff", b"\xff"), ItemType::Text);
    }

    #[test]
    fn lists_the_items_of_a_category() {
        let dictionary = Dictionary::get();
        let items = dictionary.items("Atom_Site").unwrap();
        assert!(items.contains(&"Cartn_x"));
        assert!(items.contains(&"ihm_model_id")); // from IHMCIF
        assert!(dictionary.items("nope").is_none());
    }

    #[test]
    fn a_url_uses_the_defining_dictionary_and_its_spelling() {
        let dictionary = Dictionary::get();
        assert_eq!(
            dictionary.category_url("ATOM_SITE"),
            "https://mmcif.wwpdb.org/dictionaries/mmcif_pdbx_v50.dic/Categories/atom_site.html"
        );
        assert_eq!(
            dictionary.item_url("atom_site", "CARTN_X"),
            "https://mmcif.wwpdb.org/dictionaries/mmcif_pdbx_v50.dic/Items/_atom_site.Cartn_x.html"
        );
        assert_eq!(
            dictionary.category_url("ihm_model_list"),
            "https://mmcif.wwpdb.org/dictionaries/mmcif_ihm_ext.dic/Categories/ihm_model_list.html"
        );
        assert_eq!(
            dictionary.item_url("Custom", "Value"),
            "https://mmcif.wwpdb.org/dictionaries/mmcif_pdbx_v50.dic/Items/_Custom.Value.html"
        );
    }

    #[test]
    fn describes_a_category() {
        let dictionary = Dictionary::get();
        let info = dictionary.category("ATOM_SITE").unwrap();
        assert_eq!(info.is_single_row, Some(false));
        assert_eq!(info.is_mandatory, Some(false));
        assert_eq!(info.groups, ["atom_group", "inclusive_group"]);
        let description = info.description.as_deref().unwrap();
        assert!(description.contains("about\n")); // the line break is not escaped
        assert_eq!(
            dictionary.category("entry").unwrap().is_single_row,
            Some(true)
        );
        assert!(dictionary.category("nope").is_none());
    }

    #[test]
    fn lists_relationships() {
        assert!(Dictionary::get().relationships().contains(&Relationship {
            parent_category: "entity",
            parent_item: "id",
            child_category: "atom_site",
            child_item: "label_entity_id",
        }));
    }

    #[test]
    fn unescapes_text() {
        assert_eq!(unescape(r"a\nb\tc\rd\\n\x\"), "a\nb\tc\rd\\nx\\");
    }
}
