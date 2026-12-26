//! Which metadata exports contain.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::custom_metadata::CustomFieldId;

/// Kinds of metadata that can be left out separately.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MetadataParts {
    /// Camera, lens, exposure, and capture time.
    pub camera: bool,
    pub description: bool,
    /// Authored discussion comments, without deletion tombstones.
    /// Older custom selections did not have this opt-in and keep it excluded.
    #[serde(default)]
    pub comments: bool,
    /// Copyright and creator.
    pub copyright: bool,
    pub keywords: bool,
    /// Stars and color label.
    pub rating: bool,
    /// Where the photo was taken.
    pub location: bool,
    /// Edits of Lumenark, which are not part of all metadata.
    pub edits: bool,
}

impl MetadataParts {
    pub const ALL: Self = Self {
        camera: true,
        description: true,
        comments: true,
        copyright: true,
        keywords: true,
        rating: true,
        location: true,
        edits: false,
    };
    pub const NONE: Self = Self {
        camera: false,
        description: false,
        comments: false,
        copyright: false,
        keywords: false,
        rating: false,
        location: false,
        edits: false,
    };
}

impl Default for MetadataParts {
    fn default() -> Self {
        Self::ALL
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MetadataChoice {
    #[default]
    All,
    None,
    Custom,
}

impl MetadataChoice {
    pub const ALL: [Self; 3] = [Self::All, Self::None, Self::Custom];

    pub fn name(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::None => "None",
            Self::Custom => "Custom",
        }
    }
}

/// Custom-field selection used with [`MetadataChoice::Custom`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomMetadataSelection {
    /// Whether the custom section is included at all.
    pub include: bool,
    /// Stable field IDs selected for the export.
    pub fields: BTreeSet<CustomFieldId>,
}

impl Default for CustomMetadataSelection {
    fn default() -> Self {
        Self {
            include: true,
            fields: BTreeSet::new(),
        }
    }
}

/// The metadata setting of exports.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExportMetadata {
    pub choice: MetadataChoice,
    /// Used for a custom choice.
    pub custom: MetadataParts,
    /// Custom-field inclusion and stable-ID selection.
    pub custom_fields: CustomMetadataSelection,
}

impl ExportMetadata {
    pub fn parts(&self) -> MetadataParts {
        match self.choice {
            MetadataChoice::All => MetadataParts::ALL,
            MetadataChoice::None => MetadataParts::NONE,
            MetadataChoice::Custom => self.custom,
        }
    }

    /// Resolve the choice against the fields that actually exist in the catalog.
    pub fn custom_field_ids(
        &self,
        available: impl IntoIterator<Item = CustomFieldId>,
    ) -> BTreeSet<CustomFieldId> {
        let available: BTreeSet<_> = available.into_iter().collect();
        match self.choice {
            MetadataChoice::All => available,
            MetadataChoice::None => BTreeSet::new(),
            MetadataChoice::Custom if !self.custom_fields.include => BTreeSet::new(),
            MetadataChoice::Custom => available
                .intersection(&self.custom_fields.fields)
                .copied()
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_field_choices_resolve_against_available_stable_ids() {
        let first = CustomFieldId::new();
        let second = CustomFieldId::new();
        let missing = CustomFieldId::new();
        let available = [first, second];
        let all = ExportMetadata::default();
        assert_eq!(
            all.custom_field_ids(available),
            BTreeSet::from([first, second])
        );
        let none = ExportMetadata {
            choice: MetadataChoice::None,
            ..ExportMetadata::default()
        };
        assert!(none.custom_field_ids(available).is_empty());
        let custom = ExportMetadata {
            choice: MetadataChoice::Custom,
            custom_fields: CustomMetadataSelection {
                include: true,
                fields: BTreeSet::from([first, missing]),
            },
            ..ExportMetadata::default()
        };
        assert_eq!(custom.custom_field_ids(available), BTreeSet::from([first]));
        let excluded = ExportMetadata {
            custom_fields: CustomMetadataSelection {
                include: false,
                fields: BTreeSet::from([first]),
            },
            ..custom
        };
        assert!(excluded.custom_field_ids(available).is_empty());
    }

    #[test]
    fn older_custom_selections_leave_comments_opt_in() {
        let old = r#"{
            "camera": true,
            "description": true,
            "copyright": true,
            "keywords": true,
            "rating": true,
            "location": true,
            "edits": false
        }"#;
        let parts: MetadataParts = serde_json::from_str(old).unwrap();
        assert!(!parts.comments);
        assert!(parts.camera && parts.description && parts.keywords);
        let encoded = serde_json::to_string(&MetadataParts::ALL).unwrap();
        let restored: MetadataParts = serde_json::from_str(&encoded).unwrap();
        assert!(restored.comments);
    }
}
