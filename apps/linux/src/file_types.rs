use std::path::Path;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum FileType {
    #[default]
    All,
    Image,
    Document,
    Video,
    Audio,
    Archive,
    Other,
}

const FILE_TYPES: &[(FileType, &str)] = &[
    (FileType::All, "All file types"),
    (FileType::Image, "Images"),
    (FileType::Document, "Documents"),
    (FileType::Video, "Videos"),
    (FileType::Audio, "Audio"),
    (FileType::Archive, "Archives"),
    (FileType::Other, "Other"),
];

pub fn dropdown() -> gtk::DropDown {
    gtk::DropDown::from_strings(
        &FILE_TYPES
            .iter()
            .map(|(_, label)| *label)
            .collect::<Vec<_>>(),
    )
}

pub fn selected(dropdown: &gtk::DropDown) -> FileType {
    FILE_TYPES
        .get(dropdown.selected() as usize)
        .map(|&(value, _)| value)
        .unwrap_or_default()
}

impl FileType {
    pub fn matches(self, filename: &str) -> bool {
        self == Self::All || self == file_type(filename)
    }
}

fn file_type(filename: &str) -> FileType {
    let (kind, _) = gio::content_type_guess(Some(Path::new(filename)), None);
    let mime = gio::content_type_get_mime_type(&kind);
    let mime = mime.as_deref().unwrap_or(kind.as_str());
    match mime.split_once('/') {
        Some(("image", _)) => FileType::Image,
        Some(("video", _)) => FileType::Video,
        Some(("audio", _)) | Some(("application", "ogg")) => FileType::Audio,
        Some(("text", _)) => FileType::Document,
        Some(("application", subtype)) => match subtype {
            "pdf" | "rtf" | "msword" | "epub+zip" | "postscript" => FileType::Document,
            kind if kind.starts_with("vnd.openxmlformats-officedocument.")
                || kind.starts_with("vnd.oasis.opendocument.")
                || kind.starts_with("vnd.ms-excel")
                || kind.starts_with("vnd.ms-powerpoint")
                || kind.starts_with("vnd.ms-word.") =>
            {
                FileType::Document
            }
            "zip"
            | "gzip"
            | "x-gzip"
            | "x-tar"
            | "x-compressed-tar"
            | "x-bzip"
            | "x-bzip2"
            | "x-bzip-compressed-tar"
            | "x-xz-compressed-tar"
            | "x-xz"
            | "x-7z-compressed"
            | "x-rar"
            | "vnd.rar"
            | "zstd"
            | "x-zstd-compressed-tar" => FileType::Archive,
            _ => FileType::Other,
        },
        _ => FileType::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifies_common_file_types_from_names() {
        for (filename, expected) in [
            ("photo.JPG", FileType::Image),
            ("receipt.pdf", FileType::Document),
            ("budget.xlsx", FileType::Document),
            ("clip.mp4", FileType::Video),
            ("recording.mp3", FileType::Audio),
            ("backup.tar.gz", FileType::Archive),
            ("file.unknown-unclutter-test-extension", FileType::Other),
        ] {
            assert_eq!(file_type(filename), expected, "{filename}");
        }
    }
}
