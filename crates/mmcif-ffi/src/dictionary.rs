//! The bundled dictionary. The first call of any function here reads it.
//!
//! The dictionary lives as long as the program, so nothing frees its names.

use mmcif::{Dictionary, ItemType, Relationship};

use crate::MmcifFfiBytes;

/// Text that the caller must free with `mmcif_ffi_string_free`.
#[derive(Debug)]
pub struct MmcifFfiString(String);

/// The bytes of a string, as UTF-8.
#[unsafe(no_mangle)]
pub extern "C" fn mmcif_ffi_string_bytes(string: &MmcifFfiString) -> MmcifFfiBytes {
    string.0.as_bytes().into()
}

/// Frees a string. Null is allowed.
#[unsafe(no_mangle)]
pub extern "C" fn mmcif_ffi_string_free(string: Option<Box<MmcifFfiString>>) {
    drop(string);
}

/// The type of the values of an item.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MmcifFfiItemType {
    /// Text. Also the type of unknown items.
    Text,
    /// Whole numbers.
    Integer,
    /// Numbers with a decimal point.
    Float,
}

/// An answer that the dictionary does not always have.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MmcifFfiAnswer {
    /// The dictionary does not say it.
    Unknown,
    /// No.
    No,
    /// Yes.
    Yes,
}

impl From<Option<bool>> for MmcifFfiAnswer {
    fn from(answer: Option<bool>) -> Self {
        match answer {
            None => Self::Unknown,
            Some(false) => Self::No,
            Some(true) => Self::Yes,
        }
    }
}

/// What the dictionary says about a category.
#[repr(C)]
pub struct MmcifFfiCategoryInfo {
    /// What the category is for. Its `data` is null if the dictionary has no
    /// description.
    pub description: MmcifFfiBytes,
    /// The number of category groups that it is in.
    pub group_count: usize,
    /// Whether each data block must have the category.
    pub is_mandatory: MmcifFfiAnswer,
    /// Whether the category can have only one row in a data block.
    pub is_single_row: MmcifFfiAnswer,
}

/// A link between two items: the values of the child item refer to values of the
/// parent item.
#[repr(C)]
pub struct MmcifFfiRelationship {
    /// The category of the parent item.
    pub parent_category: MmcifFfiBytes,
    /// The parent item, without its category.
    pub parent_item: MmcifFfiBytes,
    /// The category of the child item.
    pub child_category: MmcifFfiBytes,
    /// The child item, without its category.
    pub child_item: MmcifFfiBytes,
}

/// The type of an item. Upper and lower case are the same in all names here.
///
/// # Safety
///
/// `category` and `item` must point to valid bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mmcif_ffi_dictionary_item_type(
    category: MmcifFfiBytes,
    item: MmcifFfiBytes,
) -> MmcifFfiItemType {
    let (category, item) = unsafe { (category.as_slice(), item.as_slice()) };
    match Dictionary::get().item_type(category, item) {
        ItemType::Text => MmcifFfiItemType::Text,
        ItemType::Integer => MmcifFfiItemType::Integer,
        ItemType::Float => MmcifFfiItemType::Float,
    }
}

/// The number of items that a category has. 0 if the category is unknown.
///
/// # Safety
///
/// `category` must point to valid bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mmcif_ffi_dictionary_item_count(category: MmcifFfiBytes) -> usize {
    let items = Dictionary::get().items(unsafe { category.as_slice() });
    items.map_or(0, <[_]>::len)
}

/// The name of an item of a category, in the order of the dictionary.
///
/// # Safety
///
/// `category` must point to valid bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mmcif_ffi_dictionary_item_name(
    category: MmcifFfiBytes,
    item: usize,
) -> MmcifFfiBytes {
    let items = Dictionary::get().items(unsafe { category.as_slice() });
    let name = items.and_then(|items| items.get(item));
    name.map(|name| name.as_bytes()).into()
}

/// What the dictionary says about a category. All is unknown if the category is.
///
/// # Safety
///
/// `category` must point to valid bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mmcif_ffi_dictionary_category_info(
    category: MmcifFfiBytes,
) -> MmcifFfiCategoryInfo {
    let info = Dictionary::get().category(unsafe { category.as_slice() });
    let description = info.and_then(|info| info.description.as_deref());
    MmcifFfiCategoryInfo {
        description: description.map(str::as_bytes).into(),
        group_count: info.map_or(0, |info| info.groups.len()),
        is_mandatory: info.and_then(|info| info.is_mandatory).into(),
        is_single_row: info.and_then(|info| info.is_single_row).into(),
    }
}

/// The name of a group that a category is in.
///
/// # Safety
///
/// `category` must point to valid bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mmcif_ffi_dictionary_category_group(
    category: MmcifFfiBytes,
    group: usize,
) -> MmcifFfiBytes {
    let info = Dictionary::get().category(unsafe { category.as_slice() });
    let name = info.and_then(|info| info.groups.get(group));
    name.map(|name| name.as_bytes()).into()
}

/// The web page of a category. The caller must free it.
///
/// # Safety
///
/// `category` must point to valid bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mmcif_ffi_dictionary_category_url(
    category: MmcifFfiBytes,
) -> Box<MmcifFfiString> {
    let url = Dictionary::get().category_url(unsafe { category.as_slice() });
    Box::new(MmcifFfiString(url))
}

/// The web page of an item. The caller must free it.
///
/// # Safety
///
/// `category` and `item` must point to valid bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mmcif_ffi_dictionary_item_url(
    category: MmcifFfiBytes,
    item: MmcifFfiBytes,
) -> Box<MmcifFfiString> {
    let (category, item) = unsafe { (category.as_slice(), item.as_slice()) };
    Box::new(MmcifFfiString(Dictionary::get().item_url(category, item)))
}

/// The number of links between items.
#[unsafe(no_mangle)]
pub extern "C" fn mmcif_ffi_dictionary_relationship_count() -> usize {
    Dictionary::get().relationships().len()
}

/// A link between two items. Its names are empty if there is no such link.
#[unsafe(no_mangle)]
pub extern "C" fn mmcif_ffi_dictionary_relationship(relationship: usize) -> MmcifFfiRelationship {
    let link = Dictionary::get().relationships().get(relationship);
    let name = |name: fn(&Relationship) -> &'static str| link.map(|l| name(l).as_bytes()).into();
    MmcifFfiRelationship {
        parent_category: name(|link| link.parent_category),
        parent_item: name(|link| link.parent_item),
        child_category: name(|link| link.child_category),
        child_item: name(|link| link.child_item),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::text;

    fn bytes(text: &str) -> MmcifFfiBytes {
        text.as_bytes().into()
    }

    #[test]
    fn gives_types_and_items() {
        let item_type =
            |item| unsafe { mmcif_ffi_dictionary_item_type(bytes("ATOM_site"), bytes(item)) };
        assert_eq!(item_type("Cartn_x"), MmcifFfiItemType::Float);
        assert_eq!(item_type("label_seq_id"), MmcifFfiItemType::Integer);
        assert_eq!(item_type("no_such_item"), MmcifFfiItemType::Text);

        let expected = Dictionary::get().items("atom_site").unwrap();
        let count = unsafe { mmcif_ffi_dictionary_item_count(bytes("atom_site")) };
        let items: Vec<_> = (0..count)
            .map(|n| text(unsafe { mmcif_ffi_dictionary_item_name(bytes("atom_site"), n) }))
            .collect();
        assert_eq!(items, expected);
    }

    #[test]
    fn describes_a_category() {
        let expected = Dictionary::get().category("entry").unwrap();
        let info = unsafe { mmcif_ffi_dictionary_category_info(bytes("entry")) };
        assert_eq!(
            Some(text(info.description)),
            expected.description.as_deref()
        );
        assert_eq!(info.is_mandatory, expected.is_mandatory.into());
        assert_eq!(info.is_single_row, expected.is_single_row.into());
        assert!(info.group_count > 0);
        let groups: Vec<_> = (0..info.group_count)
            .map(|n| text(unsafe { mmcif_ffi_dictionary_category_group(bytes("entry"), n) }))
            .collect();
        assert_eq!(groups, expected.groups);
    }

    #[test]
    fn an_unknown_category_has_no_information() {
        let name = bytes("no_such_category");
        assert_eq!(unsafe { mmcif_ffi_dictionary_item_count(name) }, 0);
        let item = unsafe { mmcif_ffi_dictionary_item_name(name, 0) };
        assert!(item.data.is_null());
        let info = unsafe { mmcif_ffi_dictionary_category_info(name) };
        assert!(info.description.data.is_null());
        assert_eq!(info.group_count, 0);
        assert_eq!(info.is_mandatory, MmcifFfiAnswer::Unknown);
        assert_eq!(info.is_single_row, MmcifFfiAnswer::Unknown);
    }

    #[test]
    fn gives_urls() {
        let (category, item) = ("atom_site", "id");
        let url = unsafe { mmcif_ffi_dictionary_category_url(bytes(category)) };
        let expected = Dictionary::get().category_url(category);
        assert_eq!(text(mmcif_ffi_string_bytes(&url)), expected);
        mmcif_ffi_string_free(Some(url));
        let url = unsafe { mmcif_ffi_dictionary_item_url(bytes(category), bytes(item)) };
        let expected = Dictionary::get().item_url(category, item);
        assert_eq!(text(mmcif_ffi_string_bytes(&url)), expected);
    }

    #[test]
    fn gives_all_relationships() {
        let expected = Dictionary::get().relationships();
        assert_eq!(mmcif_ffi_dictionary_relationship_count(), expected.len());
        for (n, expected) in expected.iter().enumerate() {
            let link = mmcif_ffi_dictionary_relationship(n);
            assert_eq!(text(link.parent_category), expected.parent_category);
            assert_eq!(text(link.parent_item), expected.parent_item);
            assert_eq!(text(link.child_category), expected.child_category);
            assert_eq!(text(link.child_item), expected.child_item);
        }
        let none = mmcif_ffi_dictionary_relationship(expected.len());
        assert!(none.parent_category.data.is_null());
    }
}
