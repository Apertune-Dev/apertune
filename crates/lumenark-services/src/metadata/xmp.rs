//! Metadata of photos as XMP, which other applications understand (ADR-027). No access to files.

pub(crate) mod comments;
mod custom_metadata;
mod develop;
mod document;

use chrono::NaiveDateTime;
use lumenark_catalog::PhotoMetadata;
use lumenark_core::{
    CaptureTimeDetails, CaptureTimeProvenance, ColorLabel, CustomMetadataField, Description,
    DevelopPropertyBag, EditGraph, Flag, ImageId, MAX_RATING, MetadataParts, format_utc_offset,
    is_same_location, parse_utc_offset,
};
use roxmltree::Document;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use self::document::{NewProperties, Properties, Property};

const XMP: &str = "http://ns.adobe.com/xap/1.0/";
/// Contains the flags of recent versions of Lightroom.
const MEDIA: &str = "http://ns.adobe.com/xmp/1.0/DynamicMedia/";
const DC: &str = "http://purl.org/dc/elements/1.1/";
const PHOTOSHOP: &str = "http://ns.adobe.com/photoshop/1.0/";
const EXIF: &str = "http://ns.adobe.com/exif/1.0/";
const LIGHTROOM: &str = "http://ns.adobe.com/lightroom/1.0/";
const CAMERA_RAW: &str = "http://ns.adobe.com/camera-raw-settings/1.0/";
const DARKTABLE: &str = "http://darktable.sf.net/";
/// Never change this, or existing files lose their meaning.
const LUMENARK: &str = "https://github.com/Apertune-Dev/Lumenark/ns/1.0/";

/// Everything that [`update`] always replaces. Unknown properties, including ones in the
/// Lumenark namespace from a newer version, are deliberately not removed namespace-wide.
const OWN: [Property; 13] = [
    (XMP, "Rating"),
    (XMP, "Label"),
    (DC, "subject"),
    (LIGHTROOM, "hierarchicalSubject"),
    (LUMENARK, "Rating"),
    (LUMENARK, "Pick"),
    (LUMENARK, "Version"),
    (LUMENARK, "VariantId"),
    (LUMENARK, "AlreadyApplied"),
    (LUMENARK, "EditGraph"),
    (LUMENARK, "CaptureTimeDetails"),
    (LUMENARK, "Comments"),
    (LUMENARK, "Removed"),
];

/// Names edits of a version whose edits cannot be read.
const OTHER_VERSION: &str = "Another version of Lumenark";

/// Between the names of nested keywords.
const SEPARATOR: char = '|';

const EMPTY: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="Lumenark">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
 </rdf:RDF>
</x:xmpmeta>
"#;

#[derive(Error, Debug)]
pub enum XmpError {
    #[error("The XMP file is damaged: {0}")]
    Damaged(#[from] roxmltree::Error),

    #[error("The file does not contain XMP metadata")]
    NoXmp,

    #[error("The XMP file has an unusual structure, so it was not changed")]
    Unsupported,

    #[error("Edits cannot be stored: {0}")]
    Edits(#[from] lumenark_core::CoreError),

    #[error("Capture-time details cannot be stored: {0}")]
    CaptureTime(String),

    #[error("Custom metadata cannot be stored: {0}")]
    CustomMetadata(String),

    #[error("Comments cannot be stored: {0}")]
    Comments(String),
}

/// The content of a sidecar.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sidecar {
    pub metadata: PhotoMetadata,
    /// Applications with edits in the file that cannot be used here.
    pub foreign_edits: Vec<&'static str>,
    /// Foreign develop properties, retained separately from native Lumenark edits.
    pub develop: Option<DevelopPropertyBag>,
    /// The catalog entry that Lumenark wrote it for.
    pub variant: Option<String>,
    /// Versioned custom definitions, values, and per-field compatibility reports.
    pub(crate) custom: custom_metadata::CustomMetadata,
    /// The complete comment projection and any envelope problem.
    pub(crate) comments: comments::Comments,
}

/// Additional details are accepted only with the standard local value and offset they describe.
#[derive(Debug, Serialize, Deserialize)]
struct CaptureTimeEnvelope {
    local: NaiveDateTime,
    #[serde(default)]
    is_estimated: bool,
    details: CaptureTimeDetails,
}

impl CaptureTimeEnvelope {
    fn from_json(text: &str) -> Result<Self, lumenark_core::CoreError> {
        let envelope: Self = serde_json::from_str(text)?;
        envelope.details.validate()?;
        Ok(envelope)
    }

    fn to_json(&self) -> Result<String, lumenark_core::CoreError> {
        self.details.validate()?;
        Ok(serde_json::to_string(self)?)
    }
}

impl Sidecar {
    pub fn has_unreadable_edits(&self) -> bool {
        self.foreign_edits.contains(&OTHER_VERSION)
    }
}

/// Read a sidecar of any application. The edits still need the ID of the photo.
pub fn read(text: &str) -> Result<Sidecar, XmpError> {
    let document = Document::parse(text)?;
    let properties = Properties::new(&document).ok_or(XmpError::NoXmp)?;
    let develop = develop::read_properties(&document);

    let stars = |number: f32| number.round().clamp(0.0, f32::from(MAX_RATING)) as u8;
    let rating = properties.number((XMP, "Rating")).unwrap_or(0.0);
    // Rejected photos have no stars in most applications.
    let own_rating = properties.number((LUMENARK, "Rating"));
    let is_own = properties.value((LUMENARK, "Version")).is_some();
    let pick: Property = if is_own {
        (LUMENARK, "Pick")
    } else {
        (MEDIA, "pick")
    };
    let pick = properties.number(pick).unwrap_or(0.0);
    let flag = if rating < 0.0 || pick < 0.0 {
        Flag::Reject
    } else if pick > 0.0 {
        Flag::Pick
    } else {
        Flag::None
    };

    let mut foreign_edits = Vec::new();
    let is_applied = properties.value((LUMENARK, "AlreadyApplied")).is_some();
    let edits = properties
        .value((LUMENARK, "EditGraph"))
        .filter(|_| !is_applied);
    let edits = match edits.map(EditGraph::from_json) {
        Some(Ok(graph)) => Some(graph),
        Some(Err(_)) => {
            foreign_edits.push(OTHER_VERSION);
            None
        }
        None => None,
    };
    let is = |property, expected: &str| {
        let value = properties.value(property);
        value.is_some_and(|value| value.eq_ignore_ascii_case(expected))
    };
    // Exported photos look like the edits already.
    let is_unedited =
        is((CAMERA_RAW, "HasSettings"), "false") || is((CAMERA_RAW, "AlreadyApplied"), "true");
    if properties.has_namespace(CAMERA_RAW) && !is_unedited {
        foreign_edits.push("Lightroom or Camera Raw");
    }
    if properties.element((DARKTABLE, "history")).is_some() {
        foreign_edits.push("darktable");
    }

    let capture = CAPTURE_TIMES
        .iter()
        .find_map(|property| parse_capture_time(properties.value(*property)?));
    let (captured_at, capture_time_details, capture_time_is_estimated) = if let Some((
        local,
        mut details,
    )) = capture
    {
        let mut is_estimated = false;
        if let Some(text) = properties.value((LUMENARK, "CaptureTimeDetails")) {
            match CaptureTimeEnvelope::from_json(text) {
                Ok(envelope)
                    if envelope.local == local
                        && envelope.details.offset_seconds == details.offset_seconds =>
                {
                    is_estimated = envelope.is_estimated;
                    details = envelope.details;
                }
                Ok(_) => {
                    tracing::warn!("Ignoring stale Lumenark capture-time details in XMP")
                }
                Err(error) => {
                    tracing::warn!(%error, "Ignoring damaged Lumenark capture-time details in XMP")
                }
            }
        }
        (Some(local), Some(details), is_estimated)
    } else {
        (None, None, false)
    };

    let custom = custom_metadata::read(&properties);
    let comments = comments::read(&properties);
    let comment_entries = comments.entries.clone();
    Ok(Sidecar {
        metadata: PhotoMetadata {
            rating: stars(own_rating.filter(|_| rating < 0.0).unwrap_or(rating)),
            label: read_label(&properties),
            flag,
            keywords: read_keywords(&properties, is_own),
            edits,
            description: read_description(&properties),
            captured_at,
            capture_time_details,
            capture_time_is_estimated,
            comments: comment_entries,
        },
        variant: properties.value((LUMENARK, "VariantId")).map(String::from),
        foreign_edits,
        develop,
        custom,
        comments,
    })
}

/// The first one is when the photo was taken. The last one can be when it was scanned.
const CAPTURE_TIMES: [Property; 3] = [
    (PHOTOSHOP, "DateCreated"),
    (EXIF, "DateTimeOriginal"),
    (XMP, "CreateDate"),
];

/// Names of what was removed on purpose, so that the photo does not provide it again.
const REMOVED: Property = (LUMENARK, "Removed");

fn read_description(properties: &Properties) -> Description {
    let removed = properties.value(REMOVED).unwrap_or_default();
    let is_removed = |name: &str| removed.split_whitespace().any(|removed| removed == name);
    let text = |property: Property| {
        let text = properties.text(property).map(clean_text);
        text.or_else(|| is_removed(property.1).then(String::new))
    };
    let creators = properties.list((DC, "creator")).join("; ");
    let latitude = properties.value((EXIF, "GPSLatitude"));
    let longitude = properties.value((EXIF, "GPSLongitude"));
    let location = latitude.zip(longitude).and_then(|(latitude, longitude)| {
        let latitude = parse_degrees(latitude, ['N', 'S'])?;
        let longitude = parse_degrees(longitude, ['E', 'W'])?;
        let is_valid = latitude.abs() <= 90.0 && longitude.abs() <= 180.0;
        // Devices without a signal write zeros.
        (is_valid && (latitude != 0.0 || longitude != 0.0)).then_some([latitude, longitude])
    });
    Description {
        title: text((DC, "title")),
        caption: text((DC, "description")),
        copyright: text((DC, "rights")),
        creator: (!creators.is_empty())
            .then_some(creators)
            .or_else(|| text((DC, "creator"))),
        location,
        location_is_removed: location.is_none() && is_removed("location"),
    }
}

/// Without characters that XML cannot contain.
fn clean_text(text: &str) -> String {
    let is_invalid = |c: char| c.is_control() && !"\n\r\t".contains(c);
    let text = text.replace(is_invalid, " ");
    text.replace(['\u{FFFE}', '\u{FFFF}'], "")
        .trim()
        .to_string()
}

/// Degrees, minutes, and seconds with a direction, like `48,30.25N` or `48,30,15N`.
fn parse_degrees(text: &str, [positive, negative]: [char; 2]) -> Option<f64> {
    let last = text.chars().last()?.to_ascii_uppercase();
    let sign = match last {
        _ if last == positive => 1.0,
        _ if last == negative => -1.0,
        _ => return None,
    };
    let mut degrees = 0.0;
    let mut unit = 1.0;
    for part in text[..text.len() - 1].split(',') {
        let number: f64 = part.trim().parse().ok()?;
        if !(0.0..=360.0).contains(&number) {
            return None;
        }
        degrees += number / unit;
        unit *= 60.0;
    }
    // More digits than any receiver has, and always the same after writing it.
    Some((sign * degrees * 1e7).round() / 1e7)
}

fn degrees_to_text(degrees: f64, [positive, negative]: [char; 2]) -> String {
    /// Parts of a minute.
    const PARTS: u64 = 1_000_000;
    let parts = (degrees.abs() * 60.0 * PARTS as f64).round() as u64;
    let (minutes, parts) = (parts / PARTS, parts % PARTS);
    let direction = if degrees < 0.0 { negative } else { positive };
    format!("{},{}.{parts:06}{direction}", minutes / 60, minutes % 60)
}

/// The time where the photo was taken, so without the time zone. Dates can be incomplete.
fn parse_time(text: &str) -> Option<NaiveDateTime> {
    let date = chrono::NaiveDate::parse_from_str(text.get(..10)?, "%Y-%m-%d").ok()?;
    let time = text.get(10..).unwrap_or_default();
    let time = time.strip_prefix('T').unwrap_or_default();
    let number = |range: std::ops::Range<usize>| time.get(range)?.parse::<u32>().ok();
    let has_seconds = time.get(5..6) == Some(":");
    let seconds = number(6..8).filter(|_| has_seconds).unwrap_or(0);
    let hours = number(0..2).unwrap_or(0);
    date.and_hms_opt(hours, number(3..5).unwrap_or(0), seconds)
}

/// Read the local value and numeric offset without converting the local reading to UTC.
fn parse_capture_time(text: &str) -> Option<(NaiveDateTime, CaptureTimeDetails)> {
    let local = parse_time(text)?;
    let time = text.get(10..)?.trim();
    let offset = if time.ends_with(['Z', 'z']) {
        Some(0)
    } else {
        let start = time
            .char_indices()
            .find(|(_, character)| matches!(character, '+' | '-'))
            .map(|(index, _)| index);
        start.and_then(|start| parse_utc_offset(&time[start..]))
    };
    let details = CaptureTimeDetails::from_source(
        local,
        true,
        offset,
        None,
        CaptureTimeProvenance::Xmp,
        text.to_string(),
    );
    Some((local, details))
}

fn read_label(properties: &Properties) -> Option<ColorLabel> {
    if let Some(name) = properties.value((XMP, "Label")) {
        return ColorLabel::from_name(&name.to_lowercase());
    }
    let numbers = properties.list((DARKTABLE, "colorlabels"));
    Some(match *numbers.first()? {
        "0" => ColorLabel::Red,
        "1" => ColorLabel::Yellow,
        "2" => ColorLabel::Green,
        "3" => ColorLabel::Blue,
        "4" => ColorLabel::Purple,
        _ => return None,
    })
}

fn read_keywords(properties: &Properties, is_own: bool) -> Vec<Vec<String>> {
    let nested = properties.list((LIGHTROOM, "hierarchicalSubject"));
    let nested = nested.iter().map(|path| {
        let names = path.split(SEPARATOR).map(str::trim);
        let names = names.filter(|name| !name.is_empty());
        names.map(String::from).collect::<Vec<_>>()
    });
    // darktable describes its own work with some.
    let is_useful = |path: &Vec<String>| match path.as_slice() {
        [] => false,
        [first, _, ..] => is_own || first != "darktable",
        _ => true,
    };
    let mut keywords: Vec<_> = nested.filter(is_useful).collect();
    let is_same = |a: &str, b: &str| a.to_lowercase() == b.to_lowercase();
    // The flat list repeats the nested ones.
    for name in properties.list((DC, "subject")) {
        if !keywords.iter().flatten().any(|known| is_same(known, name)) {
            keywords.push(vec![name.to_string()]);
        }
    }
    // Other applications also list the keywords around one. Files of Lumenark contain exactly
    // those of the photo.
    if !is_own {
        let all = keywords.clone();
        let is_around = |path: &Vec<String>, other: &Vec<String>| {
            other.len() > path.len() && other.starts_with(path)
        };
        keywords.retain(|path| !all.iter().any(|other| is_around(path, other)));
    }
    keywords.sort();
    keywords.dedup();
    keywords
}

/// The text of a sidecar with new information. All properties of other applications in the
/// `existing` one stay as they are.
///
/// Fails if that is not possible.
#[cfg(test)]
pub fn update(
    existing: Option<&str>,
    metadata: &PhotoMetadata,
    variant: ImageId,
) -> Result<String, XmpError> {
    update_internal(existing, metadata, variant, None)
}

/// Update a sidecar and its versioned custom-metadata projection.
pub fn update_with_custom(
    existing: Option<&str>,
    metadata: &PhotoMetadata,
    variant: ImageId,
    custom: &[CustomMetadataField],
) -> Result<String, XmpError> {
    update_internal(existing, metadata, variant, Some(custom))
}

fn update_internal(
    existing: Option<&str>,
    metadata: &PhotoMetadata,
    variant: ImageId,
    custom: Option<&[CustomMetadataField]>,
) -> Result<String, XmpError> {
    let text = existing.unwrap_or(EMPTY);
    // Other applications can store more than the catalog does, such as translations and time
    // zones. So only replace what is different, in a description of its own.
    let known_sidecar = read(text)?;
    if let Some(issue) = &known_sidecar.comments.issue {
        return Err(XmpError::Comments(issue.clone()));
    }
    let known = known_sidecar.metadata.clone();
    // A legacy catalog row may not have been enriched yet. Keep compatible details already in its
    // sidecar. A different local value keeps only the original for reset, not the old offset/zone.
    let mut current = metadata.clone();
    if current.captured_at.is_some() && current.capture_time_details.is_none() {
        if current.captured_at == known.captured_at {
            if current.capture_time_is_estimated == known.capture_time_is_estimated {
                current.capture_time_details = known.capture_time_details.clone();
                current.capture_time_is_estimated = known.capture_time_is_estimated;
            }
        } else if let Some(known_details) = known.capture_time_details.clone() {
            // An offset or zone for the old local value may not apply to the edited one. Preserve
            // only the original file value, and leave reset unavailable if that was not stored.
            let mut details = CaptureTimeDetails::new(if current.capture_time_is_estimated {
                CaptureTimeProvenance::FileModified
            } else {
                CaptureTimeProvenance::Legacy
            });
            details.original = known_details.original;
            current.capture_time_details = Some(details);
        }
    }
    let metadata = &current;
    let (mut new, mut replaced) = (NewProperties::default(), Vec::new());
    add_description(&mut new, metadata, &known, &mut replaced);
    let text = if replaced.is_empty() {
        text
    } else {
        &replace(text, &replaced, &new)?
    };

    let mut new = new_properties(metadata)?;
    new.add_namespace("lumenark", LUMENARK);
    new.values.push(("lumenark:Version", "1".into()));
    new.values.push(("lumenark:VariantId", variant.to_string()));
    let description = &metadata.description;
    let texts = [
        ("title", &description.title),
        ("description", &description.caption),
        ("rights", &description.copyright),
        ("creator", &description.creator),
    ];
    let removed = texts.iter().filter(|(_, text)| text.as_deref() == Some(""));
    let mut removed: Vec<_> = removed.map(|(name, _)| *name).collect();
    if description.location_is_removed {
        removed.push("location");
    }
    if !removed.is_empty() {
        new.values.push(("lumenark:Removed", removed.join(" ")));
    }
    let result = replace(text, &OWN, &new)?;
    let result = if let Some(custom) = custom {
        let json = custom_metadata::merge(&known_sidecar.custom, custom)?;
        if json.is_some() || known_sidecar.custom.is_present() {
            let mut added = NewProperties::default();
            custom_metadata::add_properties(&mut added, json);
            replace(&result, &[custom_metadata::PROPERTY], &added)?
        } else {
            result
        }
    } else {
        result
    };
    // Nobody should lose anything because of a file that is not expected here.
    let written = read(&result).map_err(|_| XmpError::Unsupported)?;
    let custom_is_same =
        custom.is_none_or(|expected| custom_projection_matches(&written.custom.fields, expected));
    let is_same = comparable(&written.metadata) == comparable(metadata)
        && contains_description(&written.metadata, metadata)
        && written.metadata.comments == metadata.comments
        && custom_is_same;
    if !is_same {
        return Err(XmpError::Unsupported);
    }
    Ok(result)
}

fn replace(text: &str, removed: &[Property], new: &NewProperties) -> Result<String, XmpError> {
    let document = Document::parse(text)?;
    let properties = Properties::new(&document).ok_or(XmpError::NoXmp)?;
    if !properties.is_open(text) {
        return Err(XmpError::Unsupported);
    }
    Ok(properties.replace(text, removed, new))
}

/// XMP for an exported photo. `None` if it would be empty.
///
/// Flags are only useful in the library, so they are not included.
#[cfg(test)]
pub fn for_export(
    metadata: &PhotoMetadata,
    parts: MetadataParts,
    variant: ImageId,
) -> Result<Option<String>, XmpError> {
    for_export_internal(metadata, parts, variant, None)
}

/// XMP for an exported photo with selected custom fields. Only present values are emitted.
pub fn for_export_with_custom(
    metadata: &PhotoMetadata,
    parts: MetadataParts,
    variant: ImageId,
    custom: &[CustomMetadataField],
) -> Result<Option<String>, XmpError> {
    let present: Vec<_> = custom
        .iter()
        .filter(|field| field.value.is_some())
        .cloned()
        .collect();
    for_export_internal(metadata, parts, variant, Some(&present))
}

fn for_export_internal(
    metadata: &PhotoMetadata,
    parts: MetadataParts,
    variant: ImageId,
    custom: Option<&[CustomMetadataField]>,
) -> Result<Option<String>, XmpError> {
    let PhotoMetadata {
        description,
        keywords,
        ..
    } = metadata;
    let described = parts.description;
    let copyright = parts.copyright;
    let text = |is_included: bool, text: &Option<String>| {
        let text = text.clone();
        text.filter(|text| is_included && !text.is_empty())
    };
    let included = PhotoMetadata {
        rating: if parts.rating { metadata.rating } else { 0 },
        label: metadata.label.filter(|_| parts.rating),
        flag: Flag::None,
        keywords: if parts.keywords {
            keywords.clone()
        } else {
            Vec::new()
        },
        edits: metadata.edits.clone().filter(|_| parts.edits),
        description: Description {
            title: text(described, &description.title),
            caption: text(described, &description.caption),
            copyright: text(copyright, &description.copyright),
            creator: text(copyright, &description.creator),
            location: description.location.filter(|_| parts.location),
            location_is_removed: false,
        },
        captured_at: metadata.captured_at.filter(|_| parts.camera),
        capture_time_details: metadata
            .capture_time_details
            .clone()
            .filter(|_| parts.camera),
        capture_time_is_estimated: metadata.capture_time_is_estimated && parts.camera,
        comments: metadata
            .comments
            .iter()
            .filter(|comment| parts.comments && !comment.deleted)
            .cloned()
            .collect(),
    };
    let has_custom = custom.is_some_and(|fields| !fields.is_empty());
    if included == PhotoMetadata::default() && !has_custom {
        return Ok(None);
    }
    let mut new = new_properties(&included)?;
    if included.rating == 0 {
        new.values.retain(|(name, _)| *name != "xmp:Rating");
    }
    if included.edits.is_some() || has_custom || !included.comments.is_empty() {
        new.add_namespace("lumenark", LUMENARK);
        new.values.push(("lumenark:Version", "1".into()));
        new.values.push(("lumenark:VariantId", variant.to_string()));
    }
    if included.edits.is_some() {
        // Importing the exported photo must not repeat its develop edits.
        new.values.push(("lumenark:AlreadyApplied", "True".into()));
    }
    if let Some(custom) = custom {
        let json = custom_metadata::serialize(custom)?;
        custom_metadata::add_properties(&mut new, json);
    }
    let nothing = PhotoMetadata::default();
    add_description(&mut new, &included, &nothing, &mut Vec::new());
    let text = replace(EMPTY, &[], &new)?;
    if let Some(expected) = custom {
        let written = read(&text)?;
        if !custom_projection_matches(&written.custom.fields, expected)
            || written.metadata.comments != included.comments
        {
            return Err(XmpError::Unsupported);
        }
    } else {
        let written = read(&text)?;
        if written.metadata.comments != included.comments {
            return Err(XmpError::Unsupported);
        }
    }
    let text = text.split_once("?>\n").map_or(&*text, |(_, text)| text);
    // Some applications search for this.
    let begin = "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>";
    Ok(Some(format!("{begin}\n{text}<?xpacket end=\"r\"?>")))
}

/// Whether a file contains the texts, the location, and the time of the catalog. It can have
/// more, because the catalog does not know everything.
pub(crate) fn contains_description(file: &PhotoMetadata, catalog: &PhotoMetadata) -> bool {
    let has = |file: &Option<String>, catalog: &Option<String>| {
        let catalog = catalog.as_deref().map(clean_text);
        catalog.is_none_or(|text| file.as_deref().unwrap_or_default() == text)
    };
    let (ours, theirs) = (&catalog.description, &file.description);
    let has_location = ours.location.is_none_or(|ours| {
        let theirs = theirs.location;
        theirs.is_some_and(|theirs| is_same_location(ours, theirs))
    });
    has(&theirs.title, &ours.title)
        && has(&theirs.caption, &ours.caption)
        && has(&theirs.copyright, &ours.copyright)
        && has(&theirs.creator, &ours.creator)
        && has_location
        && !(ours.location_is_removed && theirs.location.is_some())
        && (catalog.captured_at.is_none()
            || (has_time(file, catalog) && has_capture_time_details(file, catalog)))
}

fn has_time(file: &PhotoMetadata, catalog: &PhotoMetadata) -> bool {
    let seconds = |metadata: &PhotoMetadata| Some(metadata.captured_at?.and_utc().timestamp());
    let offset = |metadata: &PhotoMetadata| {
        metadata
            .capture_time_details
            .as_ref()
            .and_then(|details| details.offset_seconds)
    };
    seconds(file) == seconds(catalog)
        && offset(file) == offset(catalog)
        && file.capture_time_is_estimated == catalog.capture_time_is_estimated
}

fn has_capture_time_details(file: &PhotoMetadata, catalog: &PhotoMetadata) -> bool {
    catalog
        .capture_time_details
        .as_ref()
        .is_none_or(|details| file.capture_time_details.as_ref() == Some(details))
}

/// Everything that belongs to a location, such as the altitude.
const LOCATION: [Property; 8] = [
    (EXIF, "GPSLatitude"),
    (EXIF, "GPSLongitude"),
    (EXIF, "GPSAltitude"),
    (EXIF, "GPSAltitudeRef"),
    (EXIF, "GPSTimeStamp"),
    (EXIF, "GPSMapDatum"),
    (EXIF, "GPSProcessingMethod"),
    (EXIF, "GPSVersionID"),
];

fn format_capture_time(time: NaiveDateTime, offset_seconds: Option<i32>) -> String {
    let local = time.format("%Y-%m-%dT%H:%M:%S").to_string();
    match offset_seconds.and_then(format_utc_offset) {
        Some(offset) => format!("{local}{offset}"),
        None => local,
    }
}

/// Add what differs from the `existing` file, and what to remove for it.
fn add_description(
    new: &mut NewProperties,
    metadata: &PhotoMetadata,
    existing: &PhotoMetadata,
    replaced: &mut Vec<Property>,
) {
    let (ours, theirs) = (&metadata.description, &existing.description);
    let changed = |ours: &Option<String>, theirs: &Option<String>| {
        let ours = ours.as_deref().map(clean_text);
        ours.filter(|text| theirs.as_deref().unwrap_or_default() != text)
    };
    let texts = [
        ("dc:title", "title", &ours.title, &theirs.title),
        (
            "dc:description",
            "description",
            &ours.caption,
            &theirs.caption,
        ),
        ("dc:rights", "rights", &ours.copyright, &theirs.copyright),
    ];
    for (name, property, ours, theirs) in texts {
        if let Some(text) = changed(ours, theirs) {
            if !text.is_empty() {
                new.translated.push((name, text));
            }
            replaced.push((DC, property));
        }
    }
    if let Some(names) = changed(&ours.creator, &theirs.creator) {
        let names = names.split(';').map(str::trim);
        let names = names.filter(|name| !name.is_empty()).map(String::from);
        let names: Vec<_> = names.collect();
        if !names.is_empty() {
            new.sequences.push(("dc:creator", names));
        }
        replaced.push((DC, "creator"));
    }
    if !new.translated.is_empty() || !new.sequences.is_empty() {
        new.add_namespace("dc", DC);
    }
    let is_same = |ours| {
        let theirs = theirs.location;
        theirs.is_some_and(|theirs| is_same_location(ours, theirs))
    };
    if let Some([latitude, longitude]) = ours.location.filter(|ours| !is_same(*ours)) {
        new.add_namespace("exif", EXIF);
        let latitude = degrees_to_text(latitude, ['N', 'S']);
        let longitude = degrees_to_text(longitude, ['E', 'W']);
        new.values.push(("exif:GPSLatitude", latitude));
        new.values.push(("exif:GPSLongitude", longitude));
        replaced.extend(LOCATION);
    } else if ours.location_is_removed && theirs.location.is_some() {
        replaced.extend(LOCATION);
    }
    if let Some(time) = metadata
        .captured_at
        .filter(|_| !has_time(existing, metadata))
    {
        let offset = metadata
            .capture_time_details
            .as_ref()
            .and_then(|details| details.offset_seconds);
        let time = format_capture_time(time, offset);
        new.add_namespace("xmp", XMP);
        new.add_namespace("photoshop", PHOTOSHOP);
        new.values.push(("photoshop:DateCreated", time.clone()));
        new.values.push(("xmp:CreateDate", time));
        replaced.extend(CAPTURE_TIMES);
    }
}

fn custom_projection_matches(
    written: &[CustomMetadataField],
    expected: &[CustomMetadataField],
) -> bool {
    expected.iter().all(|field| {
        let Ok(expected) = field.normalized() else {
            return false;
        };
        written.iter().any(|actual| {
            actual.definition == expected.definition && actual.value == expected.value
        })
    })
}

/// Without what a file cannot contain exactly, or in another order.
fn comparable(metadata: &PhotoMetadata) -> (u8, Option<ColorLabel>, Flag, usize, bool) {
    let has_edits = metadata.edits.is_some();
    let count = metadata.keywords.len();
    (
        metadata.rating,
        metadata.label,
        metadata.flag,
        count,
        has_edits,
    )
}

fn new_properties(metadata: &PhotoMetadata) -> Result<NewProperties, XmpError> {
    let mut new = NewProperties {
        namespaces: vec![("xmp", XMP)],
        ..NewProperties::default()
    };
    if metadata.flag == Flag::Reject {
        new.values.push(("xmp:Rating", "-1".into()));
        new.values
            .push(("lumenark:Rating", metadata.rating.to_string()));
    } else {
        new.values.push(("xmp:Rating", metadata.rating.to_string()));
    }
    if let Some(label) = metadata.label {
        // Lightroom writes a capital letter.
        let name = label.as_str();
        let name = name[..1].to_uppercase() + &name[1..];
        new.values.push(("xmp:Label", name));
    }
    if metadata.flag == Flag::Pick {
        new.values.push(("lumenark:Pick", "1".into()));
    }
    if !metadata.keywords.is_empty() {
        new.namespaces.push(("dc", DC));
        new.namespaces.push(("lr", LIGHTROOM));
        // The separator cannot be part of a name.
        let clean = |name: &String| name.replace(SEPARATOR, "/");
        let names = metadata.keywords.iter().filter_map(|names| names.last());
        let mut names: Vec<_> = names.map(clean).collect();
        names.sort();
        names.dedup();
        new.lists.push(("dc:subject", names));
        let mut paths: Vec<_> = metadata.keywords.iter().collect();
        paths.sort();
        let path = |names: &Vec<String>| {
            let names: Vec<_> = names.iter().map(clean).collect();
            names.join(&SEPARATOR.to_string())
        };
        let paths = paths.into_iter().map(path).collect();
        new.lists.push(("lr:hierarchicalSubject", paths));
    }
    if let Some(edits) = &metadata.edits {
        new.texts.push(("lumenark:EditGraph", edits.to_json()?));
    }
    if let Some(local) = metadata.captured_at {
        // Missing legacy details stay explicitly without an original. Do not invent an offset,
        // zone, raw value, or a reset original from the effective local value.
        let details = metadata.capture_time_details.clone().unwrap_or_else(|| {
            CaptureTimeDetails::new(if metadata.capture_time_is_estimated {
                CaptureTimeProvenance::FileModified
            } else {
                CaptureTimeProvenance::Legacy
            })
        });
        let envelope = CaptureTimeEnvelope {
            local,
            is_estimated: metadata.capture_time_is_estimated,
            details,
        };
        let json = envelope
            .to_json()
            .map_err(|error| XmpError::CaptureTime(error.to_string()))?;
        new.add_namespace("lumenark", LUMENARK);
        new.texts.push(("lumenark:CaptureTimeDetails", json));
    }
    let comments = comments::serialize(&metadata.comments)?;
    comments::add_properties(&mut new, comments);
    Ok(new)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumenark_core::{CommentId, PhotoComment};

    fn comment(body: &str, revision: u64, deleted: bool) -> PhotoComment {
        PhotoComment {
            id: CommentId::new(),
            author: "Ada".into(),
            body: body.into(),
            created_at: chrono::DateTime::from_timestamp(1_700_000_000, 0)
                .unwrap()
                .with_timezone(&chrono::Utc),
            revision,
            deleted,
        }
    }

    fn write(existing: Option<&str>, metadata: &PhotoMetadata) -> Result<String, XmpError> {
        update(existing, metadata, ImageId(Default::default()))
    }

    fn info() -> PhotoMetadata {
        let mut graph = EditGraph::new(ImageId(Default::default()));
        graph.base.light.exposure = 1.25;
        let sky = lumenark_core::Adjustments::with_exposure(-1.0);
        let mut layer = lumenark_core::Layer::adjustments("Sky \"<&>\" 🌅", sky);
        layer.id = lumenark_core::LayerId::nil();
        graph.layers.push(layer);
        let keyword = |path: &str| path.split('/').map(String::from).collect();
        let captured_at = parse_time("2024-05-01T10:20:30");
        PhotoMetadata {
            rating: 4,
            label: Some(ColorLabel::Green),
            flag: Flag::Pick,
            keywords: vec![keyword("Black & white"), keyword("Places/Italy/Rome")],
            edits: Some(graph),
            description: Description {
                title: Some("Sunset & \"sea\"".into()),
                caption: Some("First line\nSecond <line>".into()),
                copyright: Some("© Someone".into()),
                creator: Some("A. Photographer; B. Other".into()),
                location: Some([-48.5, 2.260_001_2]),
                location_is_removed: false,
            },
            captured_at,
            capture_time_details: captured_at.map(|local| {
                CaptureTimeDetails::from_source(
                    local,
                    true,
                    None,
                    None,
                    CaptureTimeProvenance::Xmp,
                    "2024-05-01T10:20:30".into(),
                )
            }),
            capture_time_is_estimated: false,
            comments: Vec::new(),
        }
    }

    #[test]
    fn test_everything_is_read_again() {
        let text = write(None, &info()).unwrap();
        let sidecar = read(&text).unwrap();
        assert_eq!(sidecar.metadata, info());
        assert!(sidecar.foreign_edits.is_empty());
        // The same again changes nothing, and nothing is left when all is removed.
        assert_eq!(write(Some(&text), &info()).unwrap(), text);
        let empty = write(Some(&text), &PhotoMetadata::default()).unwrap();
        let empty = read(&empty).unwrap().metadata;
        assert!(empty.is_empty());
        // The catalog does not know that other applications added these.
        assert_eq!(empty.description, info().description);
    }

    #[test]
    fn test_capture_time_offset_zone_and_original_round_trip() {
        let original_time = parse_time("2024-05-01T10:20:30").unwrap();
        let effective_time = original_time + chrono::TimeDelta::hours(2);
        let mut details = CaptureTimeDetails::from_source(
            original_time,
            true,
            Some(7_200),
            Some("Europe/Helsinki".into()),
            CaptureTimeProvenance::Exif,
            "2024:05:01 10:20:30 +02:00".into(),
        );
        details.mark_user(original_time, true);
        details.set_offset(Some(19_800));
        let metadata = PhotoMetadata {
            captured_at: Some(effective_time),
            capture_time_details: Some(details.clone()),
            ..PhotoMetadata::default()
        };

        let text = write(None, &metadata).unwrap();
        assert!(text.contains("2024-05-01T12:20:30+05:30"));
        let found = read(&text).unwrap().metadata;
        assert_eq!(found.captured_at, Some(effective_time));
        assert_eq!(found.capture_time_details, Some(details));

        // The standard value disagrees with the extension, so the extension is not trusted.
        let stale = text.replacen("+05:30", "-00:00", 2);
        let found = read(&stale).unwrap().metadata;
        let details = found.capture_time_details.unwrap();
        assert_eq!(details.offset_seconds, None);
        assert_eq!(details.provenance, CaptureTimeProvenance::Xmp);
    }

    #[test]
    fn test_reset_estimated_time_replaces_the_edited_sidecar_date() {
        let original_time = parse_time("2024-05-01T10:20:30").unwrap();
        let edited_time = original_time + chrono::TimeDelta::hours(2);
        let original = CaptureTimeDetails::from_source(
            original_time,
            false,
            None,
            None,
            CaptureTimeProvenance::FileModified,
            "mtime".into(),
        );
        let mut edited_details = original.clone();
        edited_details.mark_user(original_time, false);
        edited_details.set_offset(Some(3_600));
        let edited = PhotoMetadata {
            captured_at: Some(edited_time),
            capture_time_details: Some(edited_details),
            capture_time_is_estimated: false,
            ..PhotoMetadata::default()
        };
        let sidecar = write(None, &edited).unwrap();
        assert!(sidecar.contains("2024-05-01T12:20:30+01:00"));

        let reset = PhotoMetadata {
            captured_at: Some(original_time),
            capture_time_details: Some(original.clone()),
            capture_time_is_estimated: true,
            ..PhotoMetadata::default()
        };
        let text = write(Some(&sidecar), &reset).unwrap();
        assert!(!text.contains("2024-05-01T12:20:30+01:00"));
        let found = read(&text).unwrap().metadata;
        assert_eq!(found.captured_at, Some(original_time));
        assert!(found.capture_time_is_estimated);
        assert_eq!(found.capture_time_details, Some(original));
    }

    #[test]
    fn test_legacy_sidecar_details_are_preserved_without_fabrication() {
        let original_time = parse_time("2024-05-01T10:20:30").unwrap();
        let richer = CaptureTimeDetails::from_source(
            original_time,
            true,
            Some(7_200),
            Some("Europe/Helsinki".into()),
            CaptureTimeProvenance::Exif,
            "real raw".into(),
        );
        let existing = PhotoMetadata {
            captured_at: Some(original_time),
            capture_time_details: Some(richer.clone()),
            ..PhotoMetadata::default()
        };
        let sidecar = write(None, &existing).unwrap();

        let same = PhotoMetadata {
            captured_at: Some(original_time),
            capture_time_details: None,
            ..PhotoMetadata::default()
        };
        let text = write(Some(&sidecar), &same).unwrap();
        assert_eq!(
            read(&text).unwrap().metadata.capture_time_details,
            Some(richer)
        );

        let edited_time = original_time + chrono::TimeDelta::hours(2);
        let edited = PhotoMetadata {
            captured_at: Some(edited_time),
            capture_time_details: None,
            ..PhotoMetadata::default()
        };
        let text = write(Some(&sidecar), &edited).unwrap();
        let details = read(&text).unwrap().metadata.capture_time_details.unwrap();
        assert_eq!(details.offset_seconds, None);
        assert_eq!(details.zone_name, None);
        assert_eq!(details.provenance, CaptureTimeProvenance::Legacy);
        let original = details.original.unwrap();
        assert_eq!(original.local, original_time);
        assert_eq!(original.offset_seconds, Some(7_200));
        assert_eq!(original.raw, "real raw");

        let text = write(None, &edited).unwrap();
        let details = read(&text).unwrap().metadata.capture_time_details.unwrap();
        assert_eq!(details.offset_seconds, None);
        assert_eq!(details.original, None);
    }

    #[test]
    fn test_legacy_sidecar_adoption_requires_the_same_estimated_state() {
        let local = parse_time("2024-05-01T10:20:30").unwrap();
        let estimated_details = CaptureTimeDetails::from_source(
            local,
            false,
            Some(3_600),
            None,
            CaptureTimeProvenance::FileModified,
            "estimated raw".into(),
        );
        let estimated = PhotoMetadata {
            captured_at: Some(local),
            capture_time_details: Some(estimated_details),
            capture_time_is_estimated: true,
            ..PhotoMetadata::default()
        };
        let sidecar = write(None, &estimated).unwrap();
        let known = PhotoMetadata {
            captured_at: Some(local),
            capture_time_details: None,
            capture_time_is_estimated: false,
            ..PhotoMetadata::default()
        };

        let text = write(Some(&sidecar), &known).unwrap();
        let found = read(&text).unwrap().metadata;
        assert!(!found.capture_time_is_estimated);
        let details = found.capture_time_details.unwrap();
        assert_eq!(details.provenance, CaptureTimeProvenance::Legacy);
        assert_eq!(details.offset_seconds, None);
        assert_eq!(details.original, None);

        let known_details = CaptureTimeDetails::from_source(
            local,
            true,
            Some(7_200),
            None,
            CaptureTimeProvenance::Exif,
            "known raw".into(),
        );
        let known_sidecar = write(
            None,
            &PhotoMetadata {
                captured_at: Some(local),
                capture_time_details: Some(known_details),
                capture_time_is_estimated: false,
                ..PhotoMetadata::default()
            },
        )
        .unwrap();
        let estimated_current = PhotoMetadata {
            captured_at: Some(local),
            capture_time_details: None,
            capture_time_is_estimated: true,
            ..PhotoMetadata::default()
        };
        let text = write(Some(&known_sidecar), &estimated_current).unwrap();
        let found = read(&text).unwrap().metadata;
        assert!(found.capture_time_is_estimated);
        let details = found.capture_time_details.unwrap();
        assert_eq!(details.provenance, CaptureTimeProvenance::FileModified);
        assert_eq!(details.offset_seconds, None);
        assert_eq!(details.original, None);
    }

    #[test]
    fn test_estimated_offset_survives_export_without_becoming_known() {
        let local = parse_time("2024-05-01T10:20:30").unwrap();
        let mut details = CaptureTimeDetails::from_source(
            local,
            false,
            None,
            None,
            CaptureTimeProvenance::FileModified,
            "mtime".into(),
        );
        details.mark_user(local, false);
        details.set_offset(Some(3_600));
        let metadata = PhotoMetadata {
            captured_at: Some(local),
            capture_time_details: Some(details),
            capture_time_is_estimated: true,
            ..PhotoMetadata::default()
        };
        let text = for_export(&metadata, MetadataParts::ALL, ImageId::default())
            .unwrap()
            .unwrap();
        let found = read(&text).unwrap().metadata;
        assert_eq!(found.captured_at, Some(local));
        assert!(found.capture_time_is_estimated);
        assert_eq!(
            found.capture_time_details.unwrap().offset_seconds,
            Some(3_600)
        );
    }

    #[test]
    fn test_xmp_offsets_keep_the_local_reading_and_unknown_zone() {
        let (local, details) = parse_capture_time("2024-05-01T10:20:30+05:30").unwrap();
        assert_eq!(local, parse_time("2024-05-01T10:20:30").unwrap());
        assert_eq!(details.offset_seconds, Some(19_800));
        let (_, details) = parse_capture_time("2024-05-01T10:20:30-00:00").unwrap();
        assert_eq!(details.offset_seconds, None);
        assert!(details.original.unwrap().raw.ends_with("-00:00"));
        let (_, details) = parse_capture_time("2024-05-01T10:20:30Z").unwrap();
        assert_eq!(details.offset_seconds, Some(0));
    }

    #[test]
    fn test_rejected_photos_keep_their_stars() {
        let info = PhotoMetadata {
            rating: 3,
            flag: Flag::Reject,
            ..PhotoMetadata::default()
        };
        let text = write(None, &info).unwrap();
        assert!(text.contains(r#"xmp:Rating="-1""#));
        assert_eq!(read(&text).unwrap().metadata, info);
        let picked = PhotoMetadata {
            flag: Flag::None,
            ..info
        };
        let text = write(Some(&text), &picked).unwrap();
        assert_eq!(read(&text).unwrap().metadata, picked);
    }

    #[test]
    fn test_a_keyword_and_the_one_around_it() {
        let keyword = |path: &str| path.split('/').map(String::from).collect();
        let info = PhotoMetadata {
            keywords: vec![keyword("Places"), keyword("Places/Rome"), keyword("Rome")],
            ..PhotoMetadata::default()
        };
        let text = write(None, &info).unwrap();
        assert_eq!(read(&text).unwrap().metadata, info);
    }

    #[test]
    fn test_unusual_names_of_keywords() {
        let keywords = vec![
            vec!["a|b".to_string()],
            vec!["darktable".into()],
            vec!["darktable".into(), "x".into()],
        ];
        let info = PhotoMetadata {
            keywords,
            ..PhotoMetadata::default()
        };
        let text = write(None, &info).unwrap();
        let names = read(&text).unwrap().metadata.keywords;
        let names: Vec<_> = names.iter().map(|names| names.join(">")).collect();
        assert_eq!(names, ["a/b", "darktable", "darktable>x"]);
    }

    const LIGHTROOM_FILE: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="Adobe XMP Core 7.0">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:dc="http://purl.org/dc/elements/1.1/"
    xmlns:lr="http://ns.adobe.com/lightroom/1.0/"
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
   xmp:Rating="3"
   xmp:Label="Red"
   xmp:CreatorTool="Lightroom"
   crs:WhiteBalance="Custom"
   crs:Exposure2012="+0.50"
   crs:Highlights2012="-40"
   crs:Texture="0"
   crs:Dehaze="+12"
   crs:HueAdjustmentAqua="+5"
   crs:ToneCurveName2012="Linear"
   crs:HasCrop="True" crs:CropLeft="0.1" crs:CropTop="0" crs:CropRight="0.9" crs:CropBottom="1"
   crs:CropAngle="0">
   <dc:creator><rdf:Seq><rdf:li>A Photographer</rdf:li></rdf:Seq></dc:creator>
   <dc:subject>
    <rdf:Bag>
     <rdf:li>Italy</rdf:li>
     <rdf:li>Rome</rdf:li>
     <rdf:li>holiday</rdf:li>
    </rdf:Bag>
   </dc:subject>
   <lr:hierarchicalSubject>
    <rdf:Bag>
     <rdf:li>Places|Italy</rdf:li>
     <rdf:li>Places|Italy|Rome</rdf:li>
    </rdf:Bag>
   </lr:hierarchicalSubject>
   <crs:MaskGroupBasedCorrections><rdf:Seq><rdf:li crs:What="Correction"/></rdf:Seq></crs:MaskGroupBasedCorrections>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
"#;

    #[test]
    fn test_read_a_file_of_lightroom() {
        let Sidecar {
            metadata,
            foreign_edits,
            ..
        } = read(LIGHTROOM_FILE).unwrap();
        assert_eq!(
            (metadata.rating, metadata.label),
            (3, Some(ColorLabel::Red))
        );
        let keywords: Vec<_> = metadata.keywords.iter().map(|k| k.join("/")).collect();
        assert_eq!(keywords, ["Places/Italy/Rome", "holiday"]);
        assert_eq!(metadata.edits, None);
        assert_eq!(foreign_edits, ["Lightroom or Camera Raw"]);
        let unedited =
            LIGHTROOM_FILE.replace("crs:HasCrop=", "crs:HasSettings=\"False\" crs:HasCrop=");
        assert!(read(&unedited).unwrap().foreign_edits.is_empty());
    }

    #[test]
    fn test_lightroom_global_fixture_maps_and_preserves_foreign_xml() {
        let text = include_str!("../../tests/fixtures/lightroom-global.xmp");
        let sidecar = read(text).unwrap();
        let bag = sidecar.develop.unwrap();
        let outcome =
            lumenark_core::map_lightroom_global(&EditGraph::new(ImageId::default()), &bag);
        let graph = outcome.graph;
        assert_eq!(graph.base.light.exposure, 0.5);
        assert_eq!(graph.base.light.contrast, -20.0);
        assert_eq!(graph.base.light.highlights, -40.0);
        assert_eq!(graph.base.light.shadows, 30.0);
        assert_eq!(graph.base.color.vibrance, 25.0);
        assert_eq!(graph.base.color.saturation, -15.0);
        assert_eq!(graph.base.sharpening.amount, 40.0);
        assert_eq!(graph.base.sharpening.radius, 1.5);
        assert_eq!(graph.base.noise_reduction.luminance, 35.0);
        assert_eq!(graph.base.noise_reduction.detail, 60.0);
        assert_eq!(graph.base.noise_reduction.color, 20.0);
        assert!((graph.base.white_balance.kelvin() - 6500.0).abs() < 0.1);
        assert_eq!(graph.base.white_balance.tint, 12.0);
        assert_eq!(outcome.report.mapped.len(), 15);
        for property in [
            "crs:Dehaze",
            "crs:FutureSetting",
            "crs:MaskGroupBasedCorrections",
        ] {
            assert!(
                outcome
                    .report
                    .issues
                    .iter()
                    .any(|issue| issue.property == property)
            );
        }

        let metadata = PhotoMetadata {
            edits: Some(graph),
            ..PhotoMetadata::default()
        };
        let written = update(Some(text), &metadata, ImageId::default()).unwrap();
        for part in [
            "crs:Dehaze=\"+12\"",
            "crs:FutureSetting=\"preserve-me\"",
            "foreign:Owner=\"foreign-xml\"",
            "<rdf:li crs:What=\"Correction\"/>",
            "keep this structure",
        ] {
            assert!(written.contains(part), "missing {part}");
        }
    }

    #[test]
    fn test_other_applications_lose_nothing() {
        let text = write(Some(LIGHTROOM_FILE), &info()).unwrap();
        for part in [
            "xmp:CreatorTool=\"Lightroom\"",
            "crs:Exposure2012=\"+0.50\"",
            "crs:Dehaze=\"+12\"",
            "<rdf:li crs:What=\"Correction\"/>",
            "xmptk=\"Adobe XMP Core 7.0\"",
        ] {
            assert!(text.contains(part), "{part}");
        }
        assert!(!text.contains("<rdf:li>A Photographer</rdf:li>"));
        assert!(!text.contains("holiday") && !text.contains("Label=\"Red\""));
        assert_eq!(read(&text).unwrap().metadata, info());
        // Repeated changes do not make it longer.
        let again = write(Some(&text), &PhotoMetadata::default()).unwrap();
        assert_eq!(write(Some(&again), &info()).unwrap(), text);
        // Edits that were removed here do not come back from Lightroom.
        assert_eq!(read(&again).unwrap().metadata.edits, None);
    }

    #[test]
    fn test_read_a_file_of_darktable() {
        let text = r#"<?xml version="1.0" encoding="UTF-8"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="XMP Core 4.4.0-Exiv2">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:darktable="http://darktable.sf.net/" xmlns:lr="http://ns.adobe.com/lightroom/1.0/"
   xmp:Rating="-1" darktable:history_end="4">
   <darktable:colorlabels><rdf:Seq><rdf:li>3</rdf:li></rdf:Seq></darktable:colorlabels>
   <darktable:history><rdf:Seq><rdf:li darktable:num="0"/></rdf:Seq></darktable:history>
   <lr:hierarchicalSubject><rdf:Bag><rdf:li>darktable|format|cr2</rdf:li></rdf:Bag></lr:hierarchicalSubject>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#;
        let sidecar = read(text).unwrap();
        assert_eq!(sidecar.metadata.flag, Flag::Reject);
        assert_eq!(sidecar.metadata.label, Some(ColorLabel::Blue));
        assert!(sidecar.metadata.keywords.is_empty() && sidecar.metadata.edits.is_none());
        assert_eq!(sidecar.foreign_edits, ["darktable"]);
        let text = write(Some(text), &info()).unwrap();
        assert!(text.contains("<rdf:li darktable:num=\"0\"/>"));
        assert_eq!(read(&text).unwrap().metadata, info());
    }

    #[test]
    fn test_unusable_files_are_refused() {
        for text in ["", "no XML", "<html/>", "<a><b></a>"] {
            assert!(read(text).is_err());
            assert!(write(Some(text), &info()).is_err());
        }
        let closed = r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"/>"#;
        assert!(write(Some(closed), &info()).is_err());
        // A byte order mark is common, and other prefixes are allowed.
        let unusual = format!(
            "\u{feff}{}",
            LIGHTROOM_FILE
                .replace("rdf:", "a:")
                .replace("xmlns:rdf", "xmlns:a")
        );
        let text = write(Some(&unusual), &info()).unwrap();
        assert_eq!(read(&text).unwrap().metadata, info());
    }

    const DESCRIBED: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/"
    xmlns:exif="http://ns.adobe.com/exif/1.0/" xmlns:xmp="http://ns.adobe.com/xap/1.0/"
   exif:GPSLatitude="48,30,18S" exif:GPSLongitude="2,15.6E"
   xmp:CreateDate="2024-05-01T10:20:30.25+02:00">
   <dc:title><rdf:Alt><rdf:li xml:lang="de">Meer</rdf:li><rdf:li xml:lang="x-default">Sea</rdf:li></rdf:Alt></dc:title>
   <dc:creator><rdf:Seq><rdf:li>A</rdf:li><rdf:li>B</rdf:li></rdf:Seq></dc:creator>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#;

    #[test]
    fn test_descriptions_of_other_applications() {
        let mut metadata = read(DESCRIBED).unwrap().metadata;
        let description = &metadata.description;
        assert_eq!(description.title.as_deref(), Some("Sea"));
        assert_eq!(description.creator.as_deref(), Some("A; B"));
        assert_eq!(description.location, Some([-48.505, 2.26]));
        assert_eq!(metadata.captured_at, parse_time("2024-05-01T10:20:30"));

        // Translations and the time zone stay if nothing changed.
        metadata.rating = 5;
        let text = write(Some(DESCRIBED), &metadata).unwrap();
        for part in [">Meer<", "30.25+02:00", "48,30,18S", "<rdf:li>B</rdf:li>"] {
            assert!(text.contains(part), "{part}");
        }
        metadata.description.title = Some("Ocean".into());
        metadata.description.location = Some([10.999_999_999, -20.5]);
        let text = write(Some(&text), &metadata).unwrap();
        assert!(!text.contains(">Meer<") && text.contains("30.25+02:00"));
        assert!(text.contains("\"11,0.000000N\"") && text.contains("\"20,30.000000W\""));
        assert_eq!(
            read(&text).unwrap().metadata.description.title.unwrap(),
            "Ocean"
        );
    }

    #[test]
    fn test_unusual_times_and_places() {
        let time = |text| parse_time(text).map(|time| time.to_string());
        assert_eq!(time("2024-05-01").unwrap(), "2024-05-01 00:00:00");
        assert_eq!(time("2024-05-01T10:20Z").unwrap(), "2024-05-01 10:20:00");
        assert_eq!(
            time("2024-05-01T10:20+02:00").unwrap(),
            "2024-05-01 10:20:00"
        );
        for text in ["", "2024", "2024-13-01", "2024-05-01T25:00", "ääääääääää"] {
            assert_eq!(time(text), None, "{text}");
        }
        for text in ["", "N", "48", "48,x,N", "NaN,N", "48,30E", "é", "-1N"] {
            assert_eq!(parse_degrees(text, ['N', 'S']), None, "{text}");
        }
    }

    #[test]
    fn test_exports_contain_only_the_chosen_parts() {
        let id = ImageId(Default::default());
        let export = |parts| for_export(&info(), parts, id).unwrap();
        assert_eq!(export(MetadataParts::NONE), None);
        let text = export(MetadataParts::ALL).unwrap();
        assert!(text.contains("xmp:Rating=\"4\"") && text.contains("<rdf:li>Rome</rdf:li>"));
        assert!(text.contains("lumenark:CaptureTimeDetails"));
        assert!(!text.contains("EditGraph") && !text.contains("VariantId"));
        let expected = PhotoMetadata {
            flag: Flag::None,
            edits: None,
            ..info()
        };
        assert_eq!(read(&text).unwrap().metadata, expected);

        let text = export(MetadataParts {
            location: false,
            copyright: false,
            ..MetadataParts::ALL
        });
        let text = text.unwrap();
        assert!(!text.contains("GPS") && !text.contains("Someone") && !text.contains("creator"));

        // The exported photo looks like the edits already.
        let text = export(MetadataParts {
            edits: true,
            ..MetadataParts::NONE
        });
        let text = text.unwrap();
        assert!(text.contains("EditGraph") && !text.contains("xmp:Rating"));
        assert_eq!(read(&text).unwrap().metadata, PhotoMetadata::default());
    }

    #[test]
    fn test_removed_descriptions_stay_removed() {
        let mut metadata = read(DESCRIBED).unwrap().metadata;
        for text in lumenark_core::DescriptionText::ALL {
            metadata.description.set_text(text, "");
        }
        metadata.description.set_location(None);
        let text = write(Some(DESCRIBED), &metadata).unwrap();
        for part in ["Meer", "Sea", "GPS", "<rdf:li>A</rdf:li>"] {
            assert!(!text.contains(part), "{part}");
        }
        let mut again = read(&text).unwrap().metadata.description;
        assert_eq!(again.title.as_deref(), Some(""));
        assert!(again.location_is_removed);
        // The photo still contains them.
        again.fill(read(DESCRIBED).unwrap().metadata.description);
        assert_eq!((again.title.as_deref(), again.location), (Some(""), None));
        assert_eq!(write(Some(&text), &metadata).unwrap(), text);

        let export = for_export(&metadata, MetadataParts::ALL, ImageId(Default::default()));
        let export = export.unwrap().unwrap();
        assert!(!export.contains("Removed") && !export.contains("dc:title"));
    }

    #[test]
    fn test_comment_threads_round_trip_and_preserve_foreign_xml() {
        let active = comment("First line\nSecond <&> 🌅", 1, false);
        let deleted = comment("Deleted body", 2, true);
        let metadata = PhotoMetadata {
            comments: vec![active.clone(), deleted.clone()],
            ..PhotoMetadata::default()
        };
        let text = write(Some(LIGHTROOM_FILE), &metadata).unwrap();
        for part in [
            "xmp:CreatorTool=\"Lightroom\"",
            "crs:Exposure2012=\"+0.50\"",
            "crs:Dehaze=\"+12\"",
            "<rdf:li crs:What=\"Correction\"/>",
        ] {
            assert!(text.contains(part), "missing {part}");
        }
        let found = read(&text).unwrap();
        assert_eq!(found.metadata.comments, metadata.comments);
        assert!(found.comments.issue.is_none());

        let mut edited = active.clone();
        edited.body = "Edited ✓".into();
        edited.revision = 2;
        let metadata = PhotoMetadata {
            comments: vec![edited, deleted],
            ..PhotoMetadata::default()
        };
        let text = write(Some(&text), &metadata).unwrap();
        assert_eq!(read(&text).unwrap().metadata.comments, metadata.comments);
    }

    fn replace_envelope(text: &str, envelope: &str) -> String {
        let start = text.find("<lumenark:Comments>").unwrap();
        let end = text.find("</lumenark:Comments>").unwrap() + "</lumenark:Comments>".len();
        format!(
            "{}<lumenark:Comments>{envelope}</lumenark:Comments>{}",
            &text[..start],
            &text[end..]
        )
    }

    #[test]
    fn test_damaged_and_newer_comment_envelopes_fail_closed() {
        let metadata = PhotoMetadata {
            comments: vec![comment("Body", 1, false)],
            ..PhotoMetadata::default()
        };
        let text = write(None, &metadata).unwrap();
        for envelope in [
            "not JSON".to_string(),
            r#"{"version":2,"comments":[]}"#.to_string(),
            r#"{"version":1,"comments":[],"unknown":true}"#.to_string(),
        ] {
            let damaged = replace_envelope(&text, &envelope);
            let found = read(&damaged).unwrap();
            assert!(found.comments.issue.is_some());
            assert!(found.metadata.comments.is_empty());
            assert!(write(Some(&damaged), &metadata).is_err());
            assert_eq!(damaged, replace_envelope(&text, &envelope));
        }

        let entry = serde_json::to_string(&metadata.comments[0]).unwrap();
        let duplicate = format!("{{\"version\":1,\"comments\":[{entry},{entry}]}}");
        let damaged = replace_envelope(&text, &duplicate);
        assert!(read(&damaged).unwrap().comments.issue.is_some());
        assert!(write(Some(&damaged), &metadata).is_err());

        let duplicated_property = text.replacen(
            "</lumenark:Comments>",
            "</lumenark:Comments><lumenark:Comments>{\"version\":1,\"comments\":[]}</lumenark:Comments>",
            1,
        );
        assert!(read(&duplicated_property).unwrap().comments.issue.is_some());
        assert!(write(Some(&duplicated_property), &metadata).is_err());
    }

    #[test]
    fn test_comment_export_parts_are_active_only_and_can_stand_alone() {
        let active = comment("Visible comment", 1, false);
        let deleted = comment("Tombstone body", 4, true);
        let metadata = PhotoMetadata {
            comments: vec![active.clone(), deleted],
            ..PhotoMetadata::default()
        };
        let id = ImageId::default();
        assert_eq!(
            for_export(&metadata, MetadataParts::NONE, id).unwrap(),
            None
        );
        let custom_off = MetadataParts {
            comments: false,
            ..MetadataParts::ALL
        };
        assert_eq!(for_export(&metadata, custom_off, id).unwrap(), None);

        for parts in [
            MetadataParts::ALL,
            MetadataParts {
                comments: true,
                ..MetadataParts::NONE
            },
        ] {
            let text = for_export(&metadata, parts, id).unwrap().unwrap();
            assert!(!text.contains("Tombstone body"));
            let found = read(&text).unwrap();
            assert_eq!(found.metadata.comments, std::slice::from_ref(&active));
            assert!(found.comments.issue.is_none());
            if parts == MetadataParts::ALL {
                assert!(!text.contains("xmp:Rating"));
            } else {
                assert!(text.contains("lumenark:VariantId"));
            }
        }
    }
}
