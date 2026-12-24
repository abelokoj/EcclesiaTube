//! Strongly typed, validated domain identifiers.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::ValidationError;

fn validate_token(field: &'static str, raw: &str) -> Result<String, ValidationError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ValidationError::Empty { field });
    }
    if trimmed.chars().any(char::is_whitespace) || trimmed.len() > 256 {
        return Err(ValidationError::InvalidCharacters { field });
    }
    Ok(trimmed.to_owned())
}

macro_rules! define_id {
    ($name:ident, $field:literal, $doc:literal) => {
        #[doc = $doc]
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            /// Validates and constructs a new identifier.
            ///
            /// # Errors
            /// Returns [`ValidationError`] if the identifier is empty, contains whitespace, or
            /// exceeds 256 bytes.
            pub fn try_new(raw: impl AsRef<str>) -> Result<Self, ValidationError> {
                validate_token($field, raw.as_ref()).map(Self)
            }

            /// Returns the underlying string slice.
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }

            /// Consumes the identifier and returns the inner `String`.
            #[must_use]
            pub fn into_inner(self) -> String {
                self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl FromStr for $name {
            type Err = ValidationError;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Self::try_new(s)
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                self.as_str()
            }
        }
    };
}

define_id!(VideoId, "video_id", "Unique identifier for a video item.");
define_id!(
    ChannelId,
    "channel_id",
    "Unique identifier for a media channel."
);
define_id!(
    PlaylistId,
    "playlist_id",
    "Unique identifier for a local or remote playlist."
);
define_id!(
    ProfileId,
    "profile_id",
    "Unique identifier for a local workspace profile."
);
define_id!(
    FolderId,
    "folder_id",
    "Unique identifier for a nested subscription folder."
);
define_id!(
    TabId,
    "tab_id",
    "Unique identifier for an open desktop tab."
);

impl TabId {
    #[must_use]
    pub(crate) fn from_internal(raw: String) -> Self {
        Self(raw)
    }
}
define_id!(
    DownloadId,
    "download_id",
    "Unique identifier for an offline download job."
);
define_id!(
    PackId,
    "pack_id",
    "Unique identifier for a signed optional runtime pack."
);
